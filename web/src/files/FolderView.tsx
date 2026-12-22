import { lazy, Suspense, useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronRight, Download, File, FilePlus, FileQuestion, Folder, FolderOpen } from 'lucide-react';
import {
  Alert, Banner, Button, Chip, Dialog, EmptyState, IconButton, List, ListRow, MenuButton, Skeleton, toast, TreeView,
  download, useConfirm, useMenuAt, ViewHeader, type MenuEntry, type TreeChildren, type TreeNode,
  LoadError,
} from '@ui';
import { cn } from '@ui/lib/utils';
import { useLatest } from '@ui/lib/latest';
import { api, ApiError } from '../api/client';
import { checkoutParams, type DownloadOptions } from '../api/files';
import type { FileContent } from '../api/gen/FileContent';
import type { FileEntry } from '../api/gen/FileEntry';
import type { Session } from '../api/gen/Session';
import { copyToClipboard } from '../common/clipboard';
import { useRememberedScroll, useViewState } from '../common/viewState';
import { PreviewEdit, type PreviewEditMode } from '../common/PreviewEdit';
import { MarkdownEditor } from '../common/LazyMarkdownEditor';
import { Markdown } from '../common/LazyMarkdown';
import { isMarkdownPath } from '../common/markdownPath';
import { PlacePicker, placeKey, usePlaceName, type Place } from '../common/PlacePicker';
import { GIT_STATUS_TONE } from '../common/gitStatus';
import { EmptyPane } from '../common/EmptyPane';
import { QueryStatus } from '../common/QueryStatus';
import { useNavigationGuard } from '../shell/router';
import { CodeViewer } from './LazyCodeViewer';
import { FileSearch } from './FileSearch';
import { sessionsQuery } from '../sessions/queries';
import type { FolderViewState } from './useFolderView';
import { fileKeys } from './queries';

// The conflict diff is CodeMirror's merge view: loaded only when it is shown.
const CodeDiff = lazy(() => import('../review/CodeDiff').then((m) => ({ default: m.CodeDiff })));

const STATUS_TONE: Record<string, string> = { ...GIT_STATUS_TONE, '??': GIT_STATUS_TONE.A };
const statusLetter = (status: string) => (status === '??' ? 'U' : status.slice(0, 1));
const statusTone = (status: string) => STATUS_TONE[status] ?? STATUS_TONE[status.slice(0, 1)] ?? 'text-muted-foreground';

function StatusMark({ status }: { status: string | null }) {
  if (!status) return null;
  return <span title={`git: ${status}`} className={cn('font-mono text-2xs', statusTone(status))}>{statusLetter(status)}</span>;
}

type FileNode = TreeNode & { entry: FileEntry };

const toNode = (e: FileEntry): FileNode => ({
  id: e.path,
  label: e.name,
  hasChildren: e.dir,
  icon: e.dir ? <Folder size={13} aria-hidden /> : <File size={13} aria-hidden />,
  trailing: <StatusMark status={e.status} />,
  labelClassName: e.status === 'D' ? 'line-through text-muted-foreground' : undefined,
  title: e.path,
  entry: e,
});

/** One folder's entries, as a query (one per folder, cached by place and path). */
function useFolder(place: Place, path: string) {
  return useQuery({
    queryKey: fileKeys.folder(place.projectId, place, path),
    queryFn: () => api.listFiles(place.projectId, place, path),
  });
}

/** The checkout's files: the top level here, each folder's children loaded when it opens. */
function Files({ state, place }: { state: FolderViewState; place: Place }) {
  const root = useFolder(place, '');
  const ops = useFileOps(state, place);
  const { openMenu, menu } = useMenuAt();
  // A folder's row has a Download (as .zip) button; the one including ignored files stays in its menu.
  const node = (e: FileEntry): FileNode => ({
    ...toNode(e),
    actions: e.dir ? (
      <IconButton label={`Download ${e.name} as .zip`} size="xs" className="text-muted-foreground" onClick={() => void ops.save(e.path, { zip: true })}>
        <Download aria-hidden />
      </IconButton>
    ) : undefined,
  });
  // Called by TreeView from the open folder's own component, so it may use a hook.
  const useChildren = (n: FileNode): TreeChildren<FileNode> => {
    const q = useFolder(place, n.id);
    if (q.isPending) return { status: 'loading' };
    if (q.isError) return { status: 'error', message: q.error.message };
    return { status: 'ready', items: q.data.map(node) };
  };
  return (
    <QueryStatus query={root} what="Files" lines={6} className="px-2" retry>{(data) => (
      <>
        <TreeView<FileNode>
          aria-label="Files"
          items={data.map(node)}
          useChildren={useChildren}
          expandedKeys={state.open}
          onExpandedChange={state.setOpen}
          selectedKey={state.file}
          onAction={(n) => state.setFile(n.id)}
          onMenu={(n, at) => openMenu(at, `${n.entry.name} actions`, () => [...ops.downloads(n.entry), { separator: true }, ...ops.entries(n.entry)])}
          renderEmpty={() => <EmptyState size="inline" className="px-2 py-1">This checkout has no files.</EmptyState>}
        />
        {menu}
      </>
    )}</QueryStatus>
  );
}

/** "New file…": a path inside the checkout (folders are made as needed). */
function NewFileButton({ state, place }: { state: FolderViewState; place: Place }) {
  const ops = useFileOps(state, place);
  return (
    <MenuButton label="New file" entries={() => [{ input: 'New file path…', onSubmit: (path) => void ops.create(path) }]}>
      <IconButton label="New file" size="sm"><FilePlus aria-hidden /></IconButton>
    </MenuButton>
  );
}

/** The downloads being checked (by place, path and options), shared by every list of the files. */
const preparing = new Set<string>();

const isMissing = (e: unknown) => e instanceof ApiError && e.status === 404;

const parentOf = (path: string) => (path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '');

/**
 * Making, renaming, deleting and downloading files in the shown checkout; `entries` is a file's or folder's menu,
 * `downloads` its Download entries.
 */
function useFileOps(state: FolderViewState, place: Place) {
  const qc = useQueryClient();
  const confirm = useConfirm();
  const wt = checkoutParams(place);
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: fileKeys.folders(place.projectId, place) });
    void qc.invalidateQueries({ queryKey: fileKeys.contents(place.projectId, place) });
  };
  const fail = (e: unknown) => toast.error(e instanceof Error ? e.message : String(e));
  const create = async (path: string) => {
    try {
      const made = await api.saveFile(place.projectId, { ...wt, path, text: '' });
      refresh();
      state.setFile(made.path);
    } catch (e) { fail(e); }
  };
  const rename = async (from: string, raw: string) => {
    const to = raw.replace(/^\/+|\/+$/g, '');
    if (to === from) return;
    try {
      await api.renameFile(place.projectId, { ...wt, from, to });
      refresh();
      const shown = state.file;
      if (shown === from) state.setFile(to);
      else if (shown?.startsWith(`${from}/`)) state.setFile(to + shown.slice(from.length));
    } catch (e) { fail(e); }
  };
  const remove = async (path: string) => {
    const { ok } = await confirm({
      title: `Delete ${path.split('/').pop()}?`,
      body: <>This removes <span className="font-mono">{path}</span> from the disk. Git can bring back a committed version; uncommitted changes are lost.</>,
      action: 'Delete file',
      danger: true,
    });
    if (!ok) return;
    try {
      await api.deleteFile(place.projectId, place, path);
      refresh();
      if (state.file === path) state.setFile(null);
    } catch (e) { fail(e); }
  };
  // Checked first, so a folder over the size cap (or a file gone since) says why rather than saving an error. A
  // folder's check lists all its files, which takes a while in a big one: it says so until the download starts (the
  // download zips what the check listed), Cancel stops it, and asking again meanwhile starts nothing.
  const key = (path: string, o: DownloadOptions) => `${placeKey(place)}|${path}|${o.zip ? 'zip' : ''}|${o.ignored ? 'ignored' : ''}`;
  const save = async (path: string, o: DownloadOptions = {}) => {
    const k = key(path, o);
    if (preparing.has(k)) return;
    preparing.add(k);
    const stop = new AbortController();
    const shown = o.zip
      ? toast.info(`Preparing ${path.split('/').pop() || 'the checkout'}.zip…`, {
          duration: Infinity,
          action: { label: 'Cancel', onClick: () => stop.abort() },
        })
      : undefined;
    try {
      await api.checkFileDownload(place.projectId, place, path, o, stop.signal);
      download(api.fileDownloadUrl(place.projectId, place, path, o));
    } catch (e) {
      if (!stop.signal.aborted) fail(e);
    } finally {
      preparing.delete(k);
      if (shown !== undefined) toast.dismiss(shown);
    }
  };
  const zipEntry = (label: string, path: string, o: DownloadOptions): MenuEntry =>
    ({ label, disabled: preparing.has(key(path, o)), onSelect: () => void save(path, o) });
  const downloads = (e: Pick<FileEntry, 'path' | 'dir'>): MenuEntry[] => (e.dir
    ? [
        zipEntry('Download as .zip', e.path, { zip: true }),
        zipEntry('Download as .zip, including ignored files', e.path, { zip: true, ignored: true }),
      ]
    : [{ label: 'Download', onSelect: () => void save(e.path) }]);
  const entries = (e: Pick<FileEntry, 'path' | 'dir'>): MenuEntry[] => {
    const held = !!state.unsaved && (state.unsaved === e.path || state.unsaved.startsWith(`${e.path}/`));
    return [
      e.dir
        ? { input: `New file in ${e.path}…`, onSubmit: (name) => void create(`${e.path}/${name}`) }
        : { input: 'New file here…', onSubmit: (name) => void create(parentOf(e.path) ? `${parentOf(e.path)}/${name}` : name) },
      ...(held
        ? [
            { heading: 'Save or cancel your edits first' } as const,
            { label: 'Rename…', disabled: true, onSelect: () => {} },
            ...(e.dir ? [] : [{ label: 'Delete…', disabled: true, onSelect: () => {} }]),
          ]
        : [
            { input: 'Rename…', defaultValue: e.path, onSubmit: (to: string) => void rename(e.path, to) },
            ...(e.dir ? [] : [{ separator: true } as const, { label: 'Delete…', danger: true, onSelect: () => void remove(e.path) }]),
          ]),
    ];
  };
  return { create, rename, remove, save, downloads, entries };
}

/** The left column of the Files view: which checkout, then its files (as git sees them, `.gitignore` honoured). */
export function FolderTree({ state }: { state: FolderViewState }) {
  if (!state.place) return <EmptyState icon={<FolderOpen />}>Add a project to browse its files.</EmptyState>;
  return (
    <div className="flex flex-col gap-2 py-1">
      <div className="flex items-center gap-1 px-1">
        <div className="min-w-0 flex-1"><PlacePicker projects={state.projects} place={state.place} onPick={state.pick} remote /></div>
        <NewFileButton key={placeKey(state.place)} state={state} place={state.place} />
      </div>
      <FileSearch key={placeKey(state.place)} state={state} place={state.place}>
        <Files state={state} place={state.place} />
      </FileSearch>
    </div>
  );
}

/**
 * One folder of the checkout as its own screen (phones, PDT-120): its entries as rows, a folder opening its own screen
 * (its path ends in `/`) and a file its viewer. The top one (`dir` empty) has the checkout picker; the others a Download
 * as .zip.
 */
export function FolderList({ state, dir }: { state: FolderViewState; dir: string }) {
  if (!state.place) return <EmptyState icon={<FolderOpen />}>Add a project to browse its files.</EmptyState>;
  return (
    <div className="flex flex-col gap-2 py-1">
      {dir === '' && <div className="px-1"><PlacePicker projects={state.projects} place={state.place} onPick={state.pick} remote /></div>}
      {dir === '' ? (
        <FileSearch key={placeKey(state.place)} state={state} place={state.place}>
          <FolderEntries state={state} place={state.place} dir={dir} />
        </FileSearch>
      ) : (
        <FolderEntries key={placeKey(state.place)} state={state} place={state.place} dir={dir} />
      )}
    </div>
  );
}

function FolderEntries({ state, place, dir }: { state: FolderViewState; place: Place; dir: string }) {
  const q = useFolder(place, dir);
  const ops = useFileOps(state, place);
  const { openMenu, menu } = useMenuAt();
  return (
    <QueryStatus query={q} what="Files" lines={6} className="px-2" retry>{(data) => {
      const dirs = new Set(data.filter((e) => e.dir).map((e) => e.path));
      return (
        <>
          {dir && (
            <div className="flex justify-end px-1">
              <Button size="sm" variant="secondary" onClick={() => void ops.save(dir, { zip: true })}><Download aria-hidden /> Download as .zip</Button>
            </div>
          )}
          <List aria-label={dir ? `Files in ${dir}` : 'Files'} onAction={(path) => state.setFile(dirs.has(path) ? `${path}/` : path)}
            renderEmpty={() => <EmptyState size="inline" className="px-2 py-1">{dir ? 'This folder is empty.' : 'This checkout has no files.'}</EmptyState>}>
            {data.map((e) => (
              <ListRow key={e.path} id={e.path} title={e.name} textValue={e.name}
                className={e.status === 'D' ? 'line-through text-muted-foreground' : undefined}
                leading={e.dir ? <Folder size={15} aria-hidden /> : <File size={15} aria-hidden />}
                onMenu={(at) => openMenu(at, `${e.name} actions`, () => ops.downloads(e))}
                trailing={(e.status || e.dir) ? (
                  <span className="flex items-center gap-1">
                    <StatusMark status={e.status} />
                    {e.dir && <ChevronRight aria-hidden className="size-4 text-muted-foreground" />}
                  </span>
                ) : undefined} />
            ))}
          </List>
          {menu}
        </>
      );
    }}</QueryStatus>
  );
}

/**
 * The selected file; a Markdown file shows rendered or as source. Text files can be edited, except `readOnly` (phones
 * are view-only, PDT-120).
 */
export function FileViewer({ state, readOnly = false }: { state: FolderViewState; readOnly?: boolean }) {
  const place = state.place;
  const q = useQuery({
    queryKey: fileKeys.content(place?.projectId ?? '', place ?? { worktreeId: null }, state.file),
    queryFn: () => api.fileContent(place!.projectId, place!, state.file!),
    enabled: !!place && !!state.file,
    retry: (n, e) => !isMissing(e) && n < 3,
  });
  // Not there: a link to a folder that left out its `/` (typed, pasted or an agent's), or a file gone since. Its
  // folder's entries tell which.
  const missing = isMissing(q.error);
  const parent = parentOf(state.file ?? '');
  const siblings = useQuery({
    queryKey: fileKeys.folder(place?.projectId ?? '', place ?? { worktreeId: null }, parent),
    queryFn: () => api.listFiles(place!.projectId, place!, parent),
    enabled: !!place && missing,
  });
  const isFolder = missing && !!siblings.data?.some((e) => e.dir && e.path === state.file);
  const { openFolder } = state;
  useEffect(() => {
    if (isFolder && state.file) openFolder(state.file);
  }, [isFolder, state.file]);
  const placeName = usePlaceName(state.projects, place ?? { projectId: '', worktreeId: null });
  if (!state.file || !place) return <EmptyPane icon={<File />}>{readOnly ? 'Pick a file to view it.' : 'Pick a file to view or edit it.'}</EmptyPane>;
  if (q.isPending || isFolder || (missing && siblings.isPending)) return <Skeleton lines={8} label="Loading the file" className="p-4" />;
  if (missing) {
    return (
      <EmptyState icon={<FileQuestion />} className="mt-16 border-0"
        action={<Button size="sm" variant="secondary" onClick={() => (parent ? openFolder(parent) : state.setFile(null))}>Back to the folder</Button>}>
        This file isn’t in {placeName.projectName} › {placeName.where} any more.
      </EmptyState>
    );
  }
  if (q.isError) return <div className="p-4"><LoadError what="The file" error={q.error} onRetry={() => void q.refetch()} /></div>;
  return <OpenFile key={`${placeKey(place)}:${q.data.path}`} state={state} place={place} file={q.data} readOnly={readOnly} />;
}

/** An edit under way: the file as it was when editing started (or last saved), and the text now. */
interface Edit {
  base: FileContent & { text: string };
  text: string;
  /** What the editor started from; a new one (Reload) remounts it. */
  start: string;
  n: number;
}

const editOf = (f: FileContent, n = 0): Edit | null => (f.text === null ? null : { base: { ...f, text: f.text }, text: f.text, start: f.text, n });

/** Agent sessions working in the checkout (they may change the file too); none here in a remote instance's. */
function useAgentsAt(place: Place): Session[] {
  const sessions = useQuery(sessionsQuery(place.projectId));
  if (place.instanceId) return [];
  return (sessions.data ?? []).filter(
    (s) => s.kind === 'agent_tui' && s.status === 'running' && s.activity === 'working' && s.worktreeId === place.worktreeId,
  );
}

function OpenFile({ state, place, file: f, readOnly }: { state: FolderViewState; place: Place; file: FileContent; readOnly: boolean }) {
  const qc = useQueryClient();
  const confirm = useConfirm();
  const ops = useFileOps(state, place);
  const agents = useAgentsAt(place);
  // How the file was shown and where it was scrolled come back when it is left and opened again (PDT-379).
  const remembered = `file:${placeKey(place)}:${f.path}`;
  const [markdownView, setMarkdownView] = useViewState<'rendered' | 'source'>(`${remembered}:view`, 'rendered');
  const renderedScroll = useRememberedScroll(`${remembered}:rendered`);
  const [editView, setEditView] = useState<'edit' | 'preview'>('edit');
  // A search result opened here: shown in the source, where its line is.
  const target = state.at?.path === f.path ? state.at : undefined;
  useEffect(() => {
    if (!target) return;
    if (markdownView !== 'source') setMarkdownView('source');
    if (editView !== 'edit') setEditView('edit');
  }, [target?.n]);
  const [edit, setEdit] = useState<Edit | null>(null);
  // Saving was refused: the file changed on disk. `disk` is what is there now (null: deleted), once fetched.
  const [conflict, setConflict] = useState<{ disk?: FileContent | null; diff: boolean } | null>(null);
  const dirty = !!edit && edit.text !== edit.base.text;
  const fileKey = fileKeys.content(place.projectId, place, f.path);
  const wt = checkoutParams(place);
  const { setUnsaved } = state;
  useEffect(() => {
    if (!dirty) return;
    setUnsaved(f.path);
    return () => setUnsaved(null);
  }, [dirty, f.path]);

  useNavigationGuard(dirty, async () => (await confirm({
    title: 'Discard unsaved changes?',
    body: <>Your changes to <span className="font-mono">{f.path}</span> are not saved.</>,
    action: 'Discard changes',
    danger: true,
  })).ok);

  const tell = async (to: Session[]) => {
    try {
      await Promise.all(to.map((s) => api.tellFilesChanged(place.projectId, { sessionId: s.id, paths: [f.path] })));
      toast.success(to.length === 1 ? `${to[0].title} will be told` : `${to.length} agents will be told`, { description: 'They get the message once they are free.' });
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    }
  };

  const save = useMutation({
    mutationFn: ({ text, baseHash }: { text: string; baseHash: string | null }) =>
      api.saveFile(place.projectId, { ...wt, path: f.path, text, ...(baseHash ? { baseHash } : {}) }),
    onSuccess: (saved, { text }) => {
      qc.setQueryData(fileKey, saved);
      void qc.invalidateQueries({ queryKey: fileKeys.folders(place.projectId, place) });
      setConflict(null);
      // Typing during the save keeps the newer text unsaved.
      setEdit((e) => (e && saved.text !== null ? { ...e, base: { ...saved, text: saved.text }, text: e.text === text ? saved.text : e.text } : e));
      const working = agents;
      toast.success(`Saved ${f.path.split('/').pop()}`, working.length ? {
        description: `${working.map((s) => s.title).join(', ')} ${working.length === 1 ? 'is' : 'are'} working here.`,
        action: { label: working.length === 1 ? 'Tell the agent' : 'Tell the agents', onClick: () => void tell(working) },
        duration: 15_000,
      } : undefined);
    },
    onError: (e) => {
      if (e instanceof ApiError && e.code === 'file_changed') setConflict({ diff: false });
      else toast.error(e.message);
    },
  });
  const doSave = () => { if (edit && dirty && !save.isPending) save.mutate({ text: edit.text, baseHash: edit.base.hash }); };
  // ⌘S / Ctrl+S while editing (anywhere on the page: the browser's own save is never wanted here).
  const latestSave = useLatest(doSave);
  const editing = !!edit;
  useEffect(() => {
    if (!editing) return;
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 's') {
        e.preventDefault();
        latestSave();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [editing]);

  /** The file as it is on disk now (null when it was deleted). */
  const fetchDisk = async (): Promise<FileContent | null> => {
    try {
      const disk = await api.fileContent(place.projectId, place, f.path);
      qc.setQueryData(fileKey, disk);
      return disk;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  };
  const reload = async () => {
    try {
      const disk = await fetchDisk();
      setConflict(null);
      setEdit((e) => (disk ? editOf(disk, (e?.n ?? 0) + 1) : null));
    } catch (e) { toast.error(e instanceof Error ? e.message : String(e)); }
  };
  const showDiff = async () => {
    try {
      setConflict({ disk: await fetchDisk(), diff: true });
    } catch (e) { toast.error(e instanceof Error ? e.message : String(e)); }
  };
  const overwrite = () => {
    if (!edit || conflict?.disk === undefined) return;
    save.mutate({ text: edit.text, baseHash: conflict.disk?.hash ?? null });
  };
  const cancel = async () => {
    if (dirty && !(await confirm({ title: 'Discard unsaved changes?', body: 'Your changes are not saved.', action: 'Discard changes', danger: true })).ok) return;
    setEdit(null);
    setConflict(null);
  };

  const readable = !f.tooLarge && !f.binary && f.text !== null;
  const editable = readable && !readOnly;
  const startEdit = () => {
    setEditView('edit');
    setEdit(editOf(f));
  };
  const markdown = isMarkdownPath(f.path) && readable;
  const name = f.path.split('/').pop() ?? f.path;
  const downloadButton = <Button size="sm" variant="secondary" onClick={() => void ops.save(f.path)}><Download aria-hidden /> Download</Button>;
  return (
    <div className="flex flex-1 flex-col min-h-0">
      <ViewHeader
        title={
          // Truncates from the left so the file name stays visible (the bidi isolate keeps the path in order).
          <span className="block truncate font-mono [direction:rtl]"><bdi>{f.path}</bdi></span>
        }
        titleTooltip={f.path}
        // A phone's top bar names the file.
        titleHidden={readOnly}
        meta={
          <>
            {f.status && <Chip title={`git: ${f.status}`} className={statusTone(f.status)}>{statusLetter(f.status)}</Chip>}
            {dirty ? <span className="shrink-0 text-waiting">Unsaved changes</span> : <span className="shrink-0">{f.size.toLocaleString()} bytes</span>}
          </>
        }
        actions={
          <>
            {/* Markdown: Preview | Edit | Source in one control (Source, the text read-only, only while not editing). */}
            {markdown && (
              edit ? (
                <PreviewEdit value={editView} onChange={setEditView} />
              ) : (
                <PreviewEdit<PreviewEditMode>
                  noEdit={!editable}
                  source
                  value={markdownView === 'rendered' ? 'preview' : 'source'}
                  onChange={(v) => (v === 'edit' ? startEdit() : setMarkdownView(v === 'preview' ? 'rendered' : 'source'))}
                />
              )
            )}
            {edit ? (
              <>
                <Button size="sm" variant="secondary" onClick={() => void cancel()}>{dirty ? 'Cancel' : 'Done'}</Button>
                <Button size="sm" title="Save (⌘S)" disabled={!dirty} pending={save.isPending} onClick={doSave}>Save</Button>
              </>
            ) : (
              editable && !markdown && <Button size="sm" variant="secondary" onClick={startEdit}>Edit</Button>
            )}
            <IconButton label={`Download ${name}`} size="sm" variant="ghost" onClick={() => void ops.save(f.path)}>
              <Download aria-hidden />
            </IconButton>
            <MenuButton
              label="File actions"
              size="sm"
              placement="bottom end"
              entries={() => [
                { label: 'Copy path', onSelect: () => void copyToClipboard(f.path, 'Path copied') },
                ...(readOnly ? [] : [{ separator: true } as const, ...ops.entries({ path: f.path, dir: false })]),
              ]}
            />
          </>
        }
      />
      {edit && agents.length > 0 && (
        <Banner tone="waiting" title={agents.map((s) => s.title).join(', ')}>
          {agents.map((s) => s.title).join(', ')} {agents.length === 1 ? 'is' : 'are'} working in this checkout and may change this file too.
        </Banner>
      )}
      {conflict && (
        <div className="border-b border-border p-2">
          <Alert tone="warning" title={`${name} changed on disk since you opened it`}>
            <p>Saving was stopped so nothing is overwritten. Reload takes the file as it is now (your changes are dropped), or look at the difference and overwrite it with yours.</p>
            <div className="mt-2 flex gap-2">
              <Button size="sm" variant="secondary" onClick={() => void reload()}>Reload</Button>
              <Button size="sm" variant="secondary" onClick={() => void showDiff()}>Show diff</Button>
            </div>
          </Alert>
        </div>
      )}
      {conflict?.diff && edit && conflict.disk !== undefined && (
        <Dialog
          onClose={() => setConflict({ ...conflict, diff: false })}
          size="xl"
          title={`${name}: on disk → yours`}
          description={conflict.disk === null ? 'The file was deleted on disk. Overwrite makes it again with your text.' : 'Removed lines are on disk now; added lines are your changes.'}
          footer={
            <>
              <Button variant="secondary" onClick={() => setConflict({ ...conflict, diff: false })}>Cancel</Button>
              <Button variant="secondary" onClick={() => void reload()}>Reload</Button>
              <Button variant="danger" pending={save.isPending} onClick={overwrite}>Overwrite</Button>
            </>
          }
        >
          <div className="h-[60vh]">
            <Suspense fallback={<Skeleton lines={8} />}>
              <CodeDiff path={f.path} oldText={conflict.disk?.text ?? ''} newText={edit.text} mode="unified" wholeFile={false}
                anchors={[]} renderAnchor={() => null} onComment={() => {}} />
            </Suspense>
          </div>
        </Dialog>
      )}
      {f.tooLarge ? (
        <EmptyState icon={<FileQuestion />} action={downloadButton}>This file is over 1 MB, too large to show or edit here.</EmptyState>
      ) : f.binary || f.text === null ? (
        <EmptyState icon={<FileQuestion />} action={downloadButton}>This is a binary file.</EmptyState>
      ) : edit ? (
        <>
          {/* The editor stays mounted under the preview: it holds the text and its undo history. */}
          <div className={cn('flex-1 min-h-0', markdown && editView === 'preview' && 'hidden')}>
            {markdown ? (
              <MarkdownEditor key={edit.n} variant="file" label={f.path} value={edit.text} onChange={(text) => setEdit((e) => (e ? { ...e, text } : e))} />
            ) : (
              <CodeViewer key={edit.n} name={f.path} text={edit.start} at={target} onChange={(text) => setEdit((e) => (e ? { ...e, text } : e))} />
            )}
          </div>
          {markdown && editView === 'preview' && (
            <div className="min-h-0 flex-1 overflow-auto">
              <Markdown className="mx-auto max-w-3xl p-4">{edit.text}</Markdown>
            </div>
          )}
        </>
      ) : markdown && markdownView === 'rendered' ? (
        <div ref={renderedScroll.ref} onScroll={renderedScroll.onScroll} className="min-h-0 flex-1 overflow-auto">
          <Markdown className="mx-auto max-w-3xl p-4">{f.text}</Markdown>
        </div>
      ) : (
        <div className="flex-1 min-h-0"><CodeViewer name={f.path} text={f.text} at={target} remember={`${remembered}:code`} /></div>
      )}
    </div>
  );
}
