// What a look showed Gemini (view_media with a question, screenshot): small copies under the step
// in the trace, and a viewer for a closer look. The core keeps them with the chat (look_image).
import { useEffect, useState } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { ChevronLeft, ChevronRight, FileText, Film, Globe, Image as ImageIcon, ImageOff, Music, Presentation, Sheet as SheetIcon, X } from 'lucide-react';
import { bridge } from './tauri';
import { documentKind, type DocumentKind } from './logic';
import { cx, Tip } from './ui';

function sniffImageMime(bytes: ArrayBuffer): string {
  const b = new Uint8Array(bytes, 0, Math.min(12, bytes.byteLength));
  // A video generate_video made: an MP4 has "ftyp" at byte 4.
  if (b.length >= 12 && b[4] === 0x66 && b[5] === 0x74 && b[6] === 0x79 && b[7] === 0x70) return 'video/mp4';
  // A track generate_music made: an ID3 tag, or a bare MPEG audio frame (vision/preview.rs format).
  if (b.length >= 3 && b[0] === 0x49 && b[1] === 0x44 && b[2] === 0x33) return 'audio/mpeg';
  if (b.length >= 2 && b[0] === 0xff && (b[1] & 0xe0) === 0xe0 && b[1] !== 0xd8) return 'audio/mpeg';
  if (b.length >= 8 && b[0] === 0x89 && b[1] === 0x50 && b[2] === 0x4e && b[3] === 0x47) return 'image/png';
  if (b.length >= 12 && b[0] === 0x52 && b[1] === 0x49 && b[2] === 0x46 && b[3] === 0x46 && b[8] === 0x57 && b[9] === 0x45 && b[10] === 0x42 && b[11] === 0x50) return 'image/webp';
  return 'image/jpeg';
}

// Kept while something shows it and a minute after, so going back to a chat or reopening the
// viewer does not read it again; then let go, since a generated video or track is a few MB.
const urls = new Map<string, Promise<string | null>>();
const videos = new Set<string>();
const tracks = new Set<string>();
const users = new Map<string, number>();
const revokeTimers = new Map<string, ReturnType<typeof setTimeout>>();
const KEEP_MS = 60_000;
function hold(image: string) {
  const pending = revokeTimers.get(image);
  if (pending !== undefined) { clearTimeout(pending); revokeTimers.delete(image); }
  users.set(image, (users.get(image) ?? 0) + 1);
}
function release(image: string) {
  const left = (users.get(image) ?? 1) - 1;
  if (left > 0) { users.set(image, left); return; }
  users.delete(image);
  const pending = revokeTimers.get(image);
  if (pending !== undefined) clearTimeout(pending);
  revokeTimers.set(image, setTimeout(() => {
    revokeTimers.delete(image);
    if (users.has(image)) return;
    const url = urls.get(image);
    urls.delete(image); videos.delete(image); tracks.delete(image);
    void url?.then(u => { if (u) URL.revokeObjectURL(u); });
  }, KEEP_MS));
}
function load(image: string) {
  let url = urls.get(image);
  if (!url) {
    url = bridge.invoke('look_image', { image }).then(b => {
      const type = sniffImageMime(b);
      if (type === 'video/mp4') videos.add(image);
      if (type === 'audio/mpeg') tracks.add(image);
      return URL.createObjectURL(new Blob([b], { type }));
    }, () => {
      // Only this try failed: the next time it is shown, it is read again.
      if (urls.get(image) === url) urls.delete(image);
      return null;
    });
    urls.set(image, url);
  }
  return url;
}

/** undefined while loading, null when the preview is gone. */
function usePreview(image: string) {
  const [url, setUrl] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    let live = true;
    hold(image);
    void load(image).then(u => { if (live) setUrl(u); });
    return () => { live = false; release(image); };
  }, [image]);
  return url;
}

function Thumb({ image, label, onOpen }: { image: string; label: string; onOpen: () => void }) {
  const url = usePreview(image);
  if (url === null) {
    return (
      <Tip label={"This preview is no longer kept"}><span className="flex h-24 w-24 shrink-0 items-center justify-center rounded-md border border-line bg-raised text-muted">
        <ImageOff size={16} />
      </span></Tip>
    );
  }
  return (
    <button type="button" onClick={onOpen} aria-label={`Show ${label}`}
      className="block shrink-0 self-start overflow-hidden rounded-md border border-line bg-raised transition-colors hover:border-line-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent">
      {/* The whole picture, never cropped: a wide page or window gets narrower, not cut. */}
      {url && tracks.has(image) ? <span className="flex h-24 w-24 items-center justify-center text-muted"><Music size={20} /></span>
        : url && videos.has(image) ? <video src={url} muted preload="metadata" className="block max-h-24 w-auto max-w-[260px] object-contain" />
        : url ? <img src={url} alt="" className="block max-h-24 w-auto max-w-[260px] object-contain" draggable={false} />
        : <span className="block h-24 w-32 bg-fill" />}
    </button>
  );
}

/** The pictures under a look's step: a screenshot, an image, or a PDF's first pages. */
export function LookStrip({ images, what }: { images: string[]; what: string }) {
  const [open, setOpen] = useState<number | null>(null);
  const label = (i: number) => images.length > 1 ? `${what}, ${i + 1} of ${images.length}` : what;
  return (
    <>
      <div className="flex gap-2 overflow-x-auto pt-0.5 pb-2 pl-[26px]" aria-label={`What Gemini looked at: ${what}`}>
        {images.map((img, i) => <Thumb key={img} image={img} label={label(i)} onOpen={() => setOpen(i)} />)}
      </div>
      {open !== null && <Viewer images={images} at={open} onAt={setOpen} label={label} />}
    </>
  );
}

/** An inline generated image in Gemini's reply, clickable to open in the full-size viewer. */
export function GeneratedImage({ id, alt = 'Generated image' }: { id: string; alt?: string }) {
  const url = usePreview(id);
  const [open, setOpen] = useState<number | null>(null);
  if (url === null) {
    return (
      <div className="my-2 inline-flex items-center gap-2 rounded-lg border border-line bg-raised px-3 py-2 text-xs text-muted">
        <ImageOff size={14} />
        <span>Generated image is no longer kept</span>
      </div>
    );
  }
  if (url && tracks.has(id)) {
    return (
      <div className="my-2">
        <audio src={url} controls preload="metadata" aria-label="Generated music" className="block w-full max-w-[420px]" />
      </div>
    );
  }
  if (url && videos.has(id)) {
    // A video plays where it is, with the player's own full-screen button.
    return (
      <div className="my-2">
        <video src={url} controls preload="metadata" aria-label="Generated video"
          className="block max-h-[420px] w-auto max-w-full rounded-lg border border-line bg-black" />
      </div>
    );
  }
  return (
    <>
      <div className="my-2">
        <button type="button" onClick={() => setOpen(0)} aria-label={`Show ${alt}`}
          className="block max-w-full overflow-hidden rounded-lg border border-line bg-raised transition-colors hover:border-line-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent">
          {url ? <img src={url} alt={alt} className="block max-h-[420px] w-auto max-w-full object-contain" draggable={false} />
            : <span className="block h-48 w-64 bg-fill" />}
        </button>
      </div>
      {open !== null && <Viewer images={[id]} at={open} onAt={setOpen} label={() => alt} />}
    </>
  );
}

function Viewer({ images, at, onAt, label }: { images: string[]; at: number | null; onAt: (i: number | null) => void; label: (i: number) => string }) {
  const i = at ?? 0;
  const url = usePreview(images[i]);
  const many = images.length > 1;
  const go = (d: number) => onAt((i + d + images.length) % images.length);
  const nav = 'flex size-9 items-center justify-center rounded-full bg-black/45 text-white transition-colors hover:bg-black/65';
  return (
    <Dialog.Root open={at !== null} onOpenChange={o => { if (!o) onAt(null); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/70" />
        <Dialog.Popup className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 p-8 outline-none"
          onKeyDown={e => { if (many && e.key === 'ArrowRight') go(1); if (many && e.key === 'ArrowLeft') go(-1); }}>
          <Dialog.Title className="sr-only">{label(i)}</Dialog.Title>
          <div className="relative flex min-h-0 items-center justify-center">
            {url && tracks.has(images[i]) ? <audio src={url} controls autoPlay aria-label={label(i)} className="w-[min(480px,calc(100vw-160px))]" />
              : url && videos.has(images[i]) ? <video src={url} controls autoPlay aria-label={label(i)} className="max-h-[calc(100vh-128px)] max-w-[calc(100vw-160px)] rounded-lg shadow-2xl" />
              : url ? <img src={url} alt={label(i)} className="max-h-[calc(100vh-128px)] max-w-[calc(100vw-160px)] rounded-lg object-contain shadow-2xl" />
              : <span className="text-sm text-white/80">{url === null ? 'This preview is no longer kept.' : 'Loading'}</span>}
          </div>
          <div className="flex items-center gap-3 text-sm text-white/85">
            {many && <button type="button" className={nav} onClick={() => go(-1)} aria-label="Previous"><ChevronLeft size={18} /></button>}
            <span className="max-w-[60vw] truncate font-mono text-xs">{label(i)}</span>
            {many && <button type="button" className={nav} onClick={() => go(1)} aria-label="Next"><ChevronRight size={18} /></button>}
          </div>
          <Dialog.Close className={cx(nav, 'absolute top-5 right-5')} aria-label="Close"><X size={18} /></Dialog.Close>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const ICONS: Record<DocumentKind, typeof FileText> = {
  picture: ImageIcon, table: SheetIcon, slides: Presentation, page: Globe, video: Film, sound: Music, document: FileText,
};
export function DocumentIcon({ path, size = 14, className }: { path: string; size?: number; className?: string }) {
  const Icon = ICONS[documentKind(path)?.kind ?? 'document'];
  return <Icon size={size} className={className} aria-hidden="true" />;
}
