import { Badge } from "@astryxdesign/core/Badge";
import { Button as AstryxButton } from "@astryxdesign/core/Button";
import { CheckboxInput } from "@astryxdesign/core/CheckboxInput";
import { IconButton as AstryxIconButton } from "@astryxdesign/core/IconButton";
import { Table, TableBody, TableCell, TableHeader, TableHeaderCell, TableRow } from "@astryxdesign/core/Table";
import { MediaTheme } from "@astryxdesign/core/theme";
import { X } from "lucide-react";
import {
  type AnchorHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type Ref,
  type SyntheticEvent,
  type SelectHTMLAttributes,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { Link } from "react-router";
import { errorText } from "../api";
import { BRAND } from "../brand";
import { useKeepOpen } from "../session";
import { dismiss, notify, useAnnouncer } from "./announce";

interface ButtonProps {
  kind?: "primary" | "danger" | "quiet";
  type?: "button" | "submit";
  /** Makes it a link that looks like a button. */
  href?: string;
  download?: string;
  /** Opens the link in a new tab. */
  target?: "_blank";
  /** Read out instead of the text, where the text alone is not clear enough. */
  label?: string;
  /** Shown on hover. */
  hint?: string;
  icon?: ReactNode;
  disabled?: boolean | undefined;
  /** For a button that stays on or off. */
  pressed?: boolean;
  autoFocus?: boolean;
  describedBy?: string;
  onClick?: () => void;
  children: string;
}

const VARIANTS = { primary: "primary", danger: "destructive", quiet: "ghost" } as const;

export function Button({ kind, label, hint, disabled, describedBy, pressed, children, ...rest }: ButtonProps) {
  return (
    <AstryxButton
      label={label ?? children}
      variant={kind ? VARIANTS[kind] : "secondary"}
      isDisabled={disabled ?? false}
      {...(hint ? { tooltip: hint } : {})}
      {...(describedBy ? { "aria-describedby": describedBy } : {})}
      {...(pressed === undefined ? {} : { "aria-pressed": pressed })}
      {...rest}
    >
      {children}
    </AstryxButton>
  );
}

/**
 * Whether the button behind a submission is turned on. Buttons that are off can still have the focus,
 * so the browser lets Enter submit their form.
 */
export function canSubmit(e: SyntheticEvent<HTMLFormElement>) {
  const { submitter } = e.nativeEvent as SubmitEvent;
  return submitter?.getAttribute("aria-disabled") !== "true";
}

interface IconButtonProps {
  label: string;
  children: ReactNode;
  href?: string;
  small?: boolean;
  disabled?: boolean | undefined;
  /** For a button that stays on or off. */
  pressed?: boolean;
  onClick?: () => void;
}

/** A button showing only an icon. The label is read out, and shown on hover. */
export function IconButton({ label, children, small, disabled, pressed, ...rest }: IconButtonProps) {
  return (
    <AstryxIconButton
      label={label}
      icon={children}
      tooltip={label}
      variant="ghost"
      size={small ? "sm" : "md"}
      isDisabled={disabled ?? false}
      {...(pressed === undefined ? {} : { "aria-pressed": pressed })}
      {...rest}
    />
  );
}

/** Follows links inside the app without loading the page again. Files come from the server. */
export function AppLink({
  href = "",
  ...rest
}: AnchorHTMLAttributes<HTMLAnchorElement> & { ref?: Ref<HTMLAnchorElement> }) {
  if (href.startsWith("/") && !href.startsWith("/api/")) return <Link to={href} {...rest} />;
  return <a href={href} {...rest} />;
}

const TONES = { on: "success", changed: "info", bad: "error", plain: "neutral" } as const;

/** The state something is in. */
export function Tag({ tone = "plain", children }: { tone?: keyof typeof TONES; children: string }) {
  return <Badge variant={TONES[tone]} label={children} />;
}

interface ListProps {
  title?: string;
  heads: readonly string[];
  /** Titles of the columns with numbers. */
  numbers?: readonly string[];
  children: ReactNode;
}

/** A table whose last column holds buttons. Fill it with `ListRow`. */
export function List({ title, heads, numbers = [], children }: ListProps) {
  const id = useId();
  return (
    <section className="list" {...(title ? { "aria-labelledby": id } : {})}>
      {title && <h2 id={id}>{title}</h2>}
      <Table hasHover density="balanced">
        <TableHeader>
          <TableRow isHeaderRow>
            {heads.map((h) => (
              <TableHeaderCell key={h} scope="col" className={numbers.includes(h) ? "number" : ""}>
                {h}
              </TableHeaderCell>
            ))}
            <TableHeaderCell scope="col">
              <span className="visually-hidden">Actions</span>
            </TableHeaderCell>
          </TableRow>
        </TableHeader>
        <TableBody>{children}</TableBody>
      </Table>
    </section>
  );
}

/** One row: what it is about, the other cells, and what can be done with it. */
export function ListRow({ title, cells, actions }: { title: ReactNode; cells: ReactNode[]; actions: ReactNode }) {
  return (
    <TableRow>
      <TableCell scope="row">
        <div className="title">{title}</div>
      </TableCell>
      {cells.map((cell, i) => (
        <TableCell key={i} className={typeof cell === "number" ? "number" : ""}>
          {cell}
        </TableCell>
      ))}
      <TableCell>
        <div className="actions">{actions}</div>
      </TableCell>
    </TableRow>
  );
}

const symbol = (
  <>
    <path d="M16.6 12H15a3 3 0 0 0-3 3v9a4 4 0 0 1-8 0V4h13a3 3 0 0 1 3 3v17a4 4 0 0 0 8 0v-9a3 3 0 0 0-3-3h-1.6" />
    <rect x="24" y="2" width="6" height="6" />
  </>
);

/** Niral's symbol: one line woven through rows and columns. The browser's tab has a simpler one, public/icon.svg. */
export function Logo({ size = 20 }: { size?: number }) {
  return (
    <svg className="logo" width={size} height={size} viewBox="0 0 32 32" aria-hidden>
      {symbol}
    </svg>
  );
}

/** The symbol drawing itself over a faint copy, for as long as something takes. Say in words what it is. */
export function Loader({ size = 20 }: { size?: number }) {
  return (
    <svg className="logo loader" width={size} height={size} viewBox="0 0 32 32" aria-hidden>
      <g className="track">{symbol}</g>
      {symbol}
    </svg>
  );
}

/** Says what is being waited for, beside the loader. */
export function Loading({ children }: { children: ReactNode }) {
  return (
    <p className="loading" role="status">
      <Loader /> {children}
    </p>
  );
}

/** Fills the window until there is a page to show. */
export function LoadingPage({ children }: { children?: ReactNode }) {
  return (
    <main className="loading-page">
      <div className="loading" role="status">
        <Loader size={72} />
        {children ?? <span className="visually-hidden">Loading…</span>}
      </div>
    </main>
  );
}

interface FieldProps {
  label: ReactNode;
  hint?: ReactNode;
  error?: string | undefined;
  children: (ids: { id: string; "aria-describedby"?: string }) => ReactNode;
}

export function Field({ label, hint, error, children }: FieldProps) {
  const id = useId();
  const described = [hint && `${id}-hint`, error && `${id}-error`].filter(Boolean).join(" ");
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {hint && (
        <span className="hint" id={`${id}-hint`}>
          {hint}
        </span>
      )}
      {children({ id, ...(described ? { "aria-describedby": described } : {}) })}
      {error && (
        <span className="field-error" id={`${id}-error`}>
          {error}
        </span>
      )}
    </div>
  );
}

interface TextFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "onChange"> {
  label: ReactNode;
  hint?: ReactNode;
  value: string;
  onChange: (value: string) => void;
}

export function TextField({ label, hint, onChange, ...rest }: TextFieldProps) {
  return (
    <Field label={label} hint={hint}>
      {(ids) => <input {...ids} onChange={(e) => onChange(e.target.value)} {...rest} />}
    </Field>
  );
}

/**
 * An input that reports its value when the person is done: on Enter or on leaving it.
 * Escape brings the old value back.
 */
export function DraftInput({
  value,
  onCommit,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "value"> & {
  value: string;
  onCommit: (value: string) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const commit = () => {
    if (draft !== null && draft !== value) onCommit(draft);
    setDraft(null);
  };
  return (
    <input
      {...rest}
      value={draft ?? value}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.nativeEvent.isComposing) commit();
        if (e.key === "Escape" && draft !== null) {
          e.stopPropagation();
          setDraft(null);
        }
      }}
    />
  );
}

interface SelectProps<T extends string> extends Omit<SelectHTMLAttributes<HTMLSelectElement>, "onChange" | "value"> {
  value: T;
  options: readonly (readonly [T, string])[];
  onChange: (value: T) => void;
}

export function Select<T extends string>({ value, options, onChange, ...rest }: SelectProps<T>) {
  return (
    <select {...rest} value={value} onChange={(e) => onChange(e.target.value as T)}>
      {options.map(([key, label]) => (
        <option key={key} value={key}>
          {label}
        </option>
      ))}
    </select>
  );
}

export function Checkbox({
  label,
  detail,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  detail?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <CheckboxInput
      label={label}
      value={checked}
      isDisabled={disabled ?? false}
      onChange={onChange}
      {...(detail ? { description: detail } : {})}
    />
  );
}

interface DialogProps {
  title: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  size?: "small" | "medium" | "large";
  /** When true, closing asks first. */
  dirty?: boolean;
  onSubmit?: () => void;
}

/** A modal dialog. Render it to open it. */
export function Dialog({ title, onClose, children, footer, size, dirty, onSubmit }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  const [asking, setAsking] = useState(false);
  useKeepOpen(dirty ?? false);
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
  }, []);
  const request = () => (dirty ? setAsking(true) : onClose());
  return (
    <dialog
      ref={ref}
      className={`dialog ${size ?? "medium"}`}
      aria-labelledby={id}
      onCancel={(e) => {
        // A cancelled file picker inside the dialog also sends this event.
        if (e.target !== ref.current) return;
        e.preventDefault();
        request();
      }}
      onClose={(e) => e.target === ref.current && onClose()}
      // Shortcuts of the page behind must not see these keys.
      onKeyDown={(e) => e.stopPropagation()}
    >
      <form
        noValidate={!onSubmit}
        onSubmit={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (canSubmit(e)) onSubmit?.();
        }}
      >
        <header>
          <h1 id={id}>{title}</h1>
          <IconButton label="Close" onClick={request}>
            <X size={18} aria-hidden />
          </IconButton>
        </header>
        <div className="dialog-body">{children}</div>
        <footer>
          <span className={`unsaved ${asking ? "" : "idle"}`} id={`${id}-unsaved`}>
            Your changes are not saved.
          </span>
          {asking && (
            <Button kind="danger" onClick={onClose} describedBy={`${id}-unsaved`} autoFocus>
              Discard changes
            </Button>
          )}
          {footer}
        </footer>
      </form>
    </dialog>
  );
}

export function ConfirmDialog({
  title,
  children,
  action,
  onConfirm,
  onClose,
}: {
  title: string;
  children: ReactNode;
  action: string;
  onConfirm: () => Promise<unknown>;
  onClose: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const confirm = async () => {
    setBusy(true);
    try {
      await onConfirm();
      onClose();
    } catch (e) {
      notify(errorText(e), true);
      onClose();
    }
  };
  return (
    <Dialog
      title={title}
      size="small"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} autoFocus>
            Cancel
          </Button>
          <Button kind="danger" onClick={() => void confirm()} disabled={busy}>
            {action}
          </Button>
        </>
      }
    >
      {children}
    </Dialog>
  );
}

/** Shows a failure where it happened. */
export function ErrorNote({ error }: { error: unknown }) {
  if (!error) return null;
  return (
    <p className="error-note" role="alert">
      {errorText(error)}
    </p>
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty crop">
      <h2>{title}</h2>
      {children}
    </div>
  );
}

/** Rendered once, near the root. */
export function Announcements() {
  const { spoken, messages } = useAnnouncer();
  return (
    <>
      <div className="visually-hidden" aria-live="polite">
        {spoken}
      </div>
      <div className="toasts" aria-live="polite">
        {messages.map((m) => (
          <div key={m.id} className={`toast ${m.error ? "error" : ""}`}>
            <span>{m.text}</span>
            <MediaTheme mode="dark">
              <IconButton label="Dismiss message" onClick={() => dismiss(m.id)}>
                <X size={16} aria-hidden />
              </IconButton>
            </MediaTheme>
          </div>
        ))}
      </div>
    </>
  );
}

export function useTitle(title: string) {
  useEffect(() => {
    document.title = title ? `${title} | ${BRAND}` : BRAND;
  }, [title]);
}
