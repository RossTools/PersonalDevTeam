import { useRef, type ReactNode } from 'react';

/**
 * The browser's file picker behind a button: render `input` anywhere (it is hidden) and call `open` from the button.
 * `onFiles` gets what was picked (never nothing); picking the same file again picks it again.
 */
export function useFilePicker({ accept, multiple = false, onFiles }: {
  accept?: string;
  multiple?: boolean;
  onFiles: (files: File[]) => void;
}): { open: () => void; input: ReactNode } {
  const ref = useRef<HTMLInputElement>(null);
  const input = (
    <input
      ref={ref}
      type="file"
      accept={accept}
      multiple={multiple}
      hidden
      aria-hidden
      tabIndex={-1}
      onChange={(e) => {
        const files = [...(e.target.files ?? [])];
        e.target.value = '';
        if (files.length) onFiles(files);
      }}
    />
  );
  return { open: () => ref.current?.click(), input };
}
