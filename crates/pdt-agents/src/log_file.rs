//! Log files a process writes to on its own (a detached run, a CI command), kept to a cap while it runs, and read
//! from the end, so neither the disk nor a reader holds more than the cap (PDT-782).
//!
//! The writer must have the file open to append (`O_APPEND`, `FILE_APPEND_DATA`): [`keep_tail`] shortens it in
//! place, and an appending writer carries on at the new end where any other would leave a hole of zeros.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The most a capped log holds: past it, [`keep_tail`] keeps the last half.
pub const LOG_CAP: u64 = 16 * 1024 * 1024;

/// The line a cut log starts with.
pub const CUT: &str = "[earlier output cut]\n";

/// Opens the file at `path` to append to, creating it empty (its folder too).
pub fn create_append(path: &Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    File::create(path)?;
    OpenOptions::new().append(true).open(path)
}

/// When the file at `path` is longer than `cap`, keeps only its last `cap / 2` bytes (from a line start) after a
/// [`CUT`] line, and says how long it was and is: `Some((before, after))`. Output appended while it cuts may be lost
/// or land before the cut line; the window is one read and one write.
pub fn keep_tail(path: &Path, cap: u64) -> std::io::Result<Option<(u64, u64)>> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let len = f.metadata()?.len();
    if len <= cap {
        return Ok(None);
    }
    // From the byte before, so a line starting right at the cut is kept.
    let from = len - cap / 2 - 1;
    f.seek(SeekFrom::Start(from))?;
    let mut tail = Vec::new();
    // Up to the end now, which may have moved on: never more than the cap.
    (&mut f).take(cap).read_to_end(&mut tail)?;
    let before = from + tail.len() as u64;
    match tail.iter().position(|&b| b == b'\n') {
        Some(i) => drop(tail.drain(..=i)),
        None => tail.clear(),
    }
    let mut out = CUT.as_bytes().to_vec();
    out.extend_from_slice(&tail);
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&out)?;
    f.set_len(out.len() as u64)?;
    Ok(Some((before, out.len() as u64)))
}

/// The last `n` bytes of the file at `path` (all of it when shorter).
pub fn tail_bytes(path: &Path, n: u64) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(n)))?;
    let mut out = Vec::new();
    f.take(n).read_to_end(&mut out)?;
    Ok(out)
}

/// The file at `path`'s last `n` lines (each without its line ending, in order), and whether there are more before.
pub fn tail_lines(path: &Path, n: usize) -> std::io::Result<(Vec<String>, bool)> {
    let mut rev = RevLines::open(path)?;
    let mut lines: Vec<String> = rev.by_ref().take(n).map(|l| String::from_utf8_lossy(&l).into_owned()).collect();
    lines.reverse();
    let more = rev.next().is_some();
    Ok((lines, more))
}

/// A file's lines from the last to the first, each without its line ending, read a chunk at a time from the end.
pub struct RevLines {
    file: File,
    /// Where in the file `buf` starts.
    pos: u64,
    /// Read, and not yet handed out.
    buf: Vec<u8>,
    started: bool,
    done: bool,
}

const CHUNK: u64 = 64 * 1024;

impl RevLines {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = File::open(path)?;
        let pos = file.metadata()?.len();
        Ok(Self { file, pos, buf: Vec::new(), started: false, done: pos == 0 })
    }

    /// Reads the chunk before `buf` into it; false at the file's start.
    fn read_back(&mut self) -> bool {
        if self.pos == 0 {
            return false;
        }
        let from = self.pos.saturating_sub(CHUNK);
        let mut chunk = vec![0u8; (self.pos - from) as usize];
        if self.file.seek(SeekFrom::Start(from)).is_err() || self.file.read_exact(&mut chunk).is_err() {
            self.pos = 0;
            return false;
        }
        chunk.extend_from_slice(&self.buf);
        self.buf = chunk;
        self.pos = from;
        true
    }
}

impl Iterator for RevLines {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Vec<u8>> {
        if self.done {
            return None;
        }
        if !self.started {
            self.started = true;
            self.read_back();
            // A final line ending ends the last line; it doesn't start an empty one.
            if self.buf.last() == Some(&b'\n') {
                self.buf.pop();
            }
        }
        loop {
            if let Some(i) = self.buf.iter().rposition(|&b| b == b'\n') {
                let mut line = self.buf.split_off(i + 1);
                self.buf.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Some(line);
            }
            if !self.read_back() {
                self.done = true;
                let mut line = std::mem::take(&mut self.buf);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Some(line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CUT, RevLines, create_append, keep_tail, tail_bytes, tail_lines};
    use std::io::Write;

    #[test]
    fn a_log_past_the_cap_keeps_its_last_half_from_a_line_start() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("logs").join("run.log");
        let mut w = create_append(&path).unwrap();
        w.write_all(b"aaaa\nbbbb\ncccc\n").unwrap();
        assert_eq!(keep_tail(&path, 20).unwrap(), None, "under the cap it stays whole");
        w.write_all(b"dddd\neeee\n").unwrap();
        let cut = keep_tail(&path, 20).unwrap();
        let kept = format!("{CUT}dddd\neeee\n");
        assert_eq!(cut, Some((25, kept.len() as u64)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), kept);
        // The writer appends at the new end, leaving no hole.
        w.write_all(b"ffff\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{CUT}dddd\neeee\nffff\n"));
    }

    #[test]
    fn the_end_of_a_file_is_read_without_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("run.log");
        std::fs::write(&path, "one\r\ntwo\n\nthree\nfour").unwrap();
        assert_eq!(tail_bytes(&path, 4).unwrap(), b"four");
        assert_eq!(tail_bytes(&path, 100).unwrap().len(), 20);
        let lines: Vec<String> = RevLines::open(&path).unwrap().map(|l| String::from_utf8(l).unwrap()).collect();
        assert_eq!(lines, ["four", "three", "", "two", "one"]);
        assert_eq!(tail_lines(&path, 2).unwrap(), (vec!["three".to_string(), "four".to_string()], true));
        assert!(!tail_lines(&path, 5).unwrap().1, "five lines, no more");
        std::fs::write(&path, "").unwrap();
        assert_eq!(RevLines::open(&path).unwrap().count(), 0);
        std::fs::write(&path, "\n").unwrap();
        assert_eq!(RevLines::open(&path).unwrap().collect::<Vec<_>>(), [b"".to_vec()]);
    }

    #[test]
    fn lines_longer_than_a_chunk_are_read_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("run.log");
        let long = "x".repeat(200 * 1024);
        std::fs::write(&path, format!("first\n{long}\nlast\n")).unwrap();
        let lines: Vec<Vec<u8>> = RevLines::open(&path).unwrap().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].len(), long.len());
        assert_eq!(lines[2], b"first");
    }
}
