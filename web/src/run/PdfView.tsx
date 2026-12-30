import { ZoomIn, ZoomOut } from "lucide-react";
import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { ErrorNote, IconButton, Loader } from "../ui";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

const ZOOMS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3];
/** PDF points to CSS pixels at 100%. */
const CSS_PER_POINT = 96 / 72;

interface PdfViewProps {
  /** Where the API has the file. */
  path: string;
  /** What the API makes the file from, if it needs something. A new object loads it again. */
  body?: unknown;
  /** What the pages are, for people who cannot see them. */
  label: string;
  children?: ReactNode;
  /** Something to know about the pages. */
  note?: ReactNode;
  /** Buttons for saving the report. */
  exports?: ReactNode;
  /** Shown instead if the pages cannot be loaded. Without it, the reason is. */
  otherwise?: ReactNode;
}

/** Shows the pages of a PDF. */
export function PdfView({ path, body, label, children, note, exports, otherwise }: PdfViewProps) {
  const [doc, setDoc] = useState<pdfjs.PDFDocumentProxy | null>(null);
  const [size, setSize] = useState({ width: 595, height: 842 });
  const [error, setError] = useState<unknown>(null);
  const [zoom, setZoom] = useState(1);
  const [current, setCurrent] = useState(1);
  const pages = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const abort = new AbortController();
    let task: pdfjs.PDFDocumentLoadingTask | null = null;
    const load = async () => {
      const data = await api.bytes(path, abort.signal, body);
      task = pdfjs.getDocument({ data });
      const loaded = await task.promise;
      // Every page of a report has the same size.
      const { width, height } = (await loaded.getPage(1)).getViewport({ scale: 1 });
      if (abort.signal.aborted) return;
      setSize({ width, height });
      setDoc(loaded);
    };
    load().catch((e: unknown) => {
      if (!abort.signal.aborted) setError(e);
    });
    return () => {
      abort.abort();
      void task?.destroy();
    };
  }, [path, body]);

  const step = (by: number) => {
    const next = ZOOMS[ZOOMS.indexOf(zoom) + by];
    if (next) setZoom(next);
  };
  if (error && otherwise) return otherwise;
  const count = doc?.numPages ?? 0;
  const height = size.height * CSS_PER_POINT * zoom;
  return (
    <div className="pdf">
      <div className="pdf-bar">
        <span className="grow" aria-live="off">
          {doc
            ? `Page ${current} of ${count}`
            : !error && (
                <span className="loading">
                  <Loader /> Loading pages…
                </span>
              )}
        </span>
        {children}
        <IconButton label="Smaller" onClick={() => step(-1)} disabled={zoom === ZOOMS[0]}>
          <ZoomOut size={18} aria-hidden />
        </IconButton>
        <span>{Math.round(zoom * 100)}%</span>
        <IconButton label="Larger" onClick={() => step(1)} disabled={zoom === ZOOMS.at(-1)}>
          <ZoomIn size={18} aria-hidden />
        </IconButton>
        {exports}
      </div>
      {note}
      <ErrorNote error={error} />
      <div
        className="pdf-pages"
        ref={pages}
        tabIndex={0}
        role="region"
        aria-label={label}
        onScroll={(e) => {
          const at = e.currentTarget.scrollTop + e.currentTarget.clientHeight / 3;
          setCurrent(Math.min(count, Math.max(1, Math.ceil(at / (height + 16)))));
        }}
      >
        {doc &&
          Array.from({ length: count }, (_, i) => <Page key={i} doc={doc} number={i + 1} zoom={zoom} size={size} />)}
      </div>
    </div>
  );
}

interface PageProps {
  doc: pdfjs.PDFDocumentProxy;
  number: number;
  zoom: number;
  size: { width: number; height: number };
}

/** Draws itself only while near the visible part, so long reports stay light. */
function Page({ doc, number, zoom, size }: PageProps) {
  const host = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(false);
  const scale = CSS_PER_POINT * zoom;

  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const observer = new IntersectionObserver(([entry]) => setNear(entry?.isIntersecting ?? false), {
      root: element.parentElement,
      rootMargin: "100% 0px",
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const element = host.current;
    if (!near || !element) return;
    let stopped = false;
    let drawing: pdfjs.RenderTask | null = null;
    let text: pdfjs.TextLayer | null = null;
    const draw = async () => {
      const page = await doc.getPage(number);
      if (stopped) return;
      const density = Math.min(window.devicePixelRatio || 1, 2);
      const viewport = page.getViewport({ scale: scale * density });
      const canvas = document.createElement("canvas");
      canvas.width = Math.floor(viewport.width);
      canvas.height = Math.floor(viewport.height);
      canvas.style.width = "100%";
      drawing = page.render({ canvas, viewport });
      await drawing.promise;
      if (stopped) return;
      // The text lies invisibly over the picture, for selecting, searching and reading out.
      const layer = document.createElement("div");
      layer.className = "text-layer";
      element.replaceChildren(canvas, layer);
      text = new pdfjs.TextLayer({
        textContentSource: page.streamTextContent(),
        container: layer,
        viewport: page.getViewport({ scale }),
      });
      await text.render();
    };
    draw().catch((e: unknown) => {
      if (!stopped) console.error(e);
    });
    return () => {
      stopped = true;
      drawing?.cancel();
      text?.cancel();
      element.replaceChildren();
    };
  }, [doc, number, near, scale]);

  return (
    <div
      ref={host}
      className="pdf-page"
      role="group"
      aria-label={`Page ${number}`}
      style={{
        width: size.width * scale,
        height: size.height * scale,
        ["--total-scale-factor" as string]: scale,
      }}
    />
  );
}
