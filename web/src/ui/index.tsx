import { X } from "lucide-react";
import {
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { errorText } from "../api";
import { dismiss, notify, useAnnouncer } from "./announce";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  kind?: "primary" | "danger" | "quiet";
}

export function Button({ kind, className = "", ...rest }: ButtonProps) {
  return <button type="button" className={`button ${kind ?? ""} ${className}`} {...rest} />;
}

interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  label: string;
}

/** A button showing only an icon. The label is read out, and shown on hover. */
export function IconButton({ label, className = "", ...rest }: IconButtonProps) {
  return (
    <button
      type="button"
      className={`icon-button ${className}`}
      aria-label={label}
      title={label}
      {...rest}
    />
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

interface SelectProps<T extends string>
  extends Omit<SelectHTMLAttributes<HTMLSelectElement>, "onChange" | "value"> {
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
  checked,
  onChange,
  disabled,
}: {
  label: ReactNode;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  const id = useId();
  return (
    <div className="checkbox">
      <input
        type="checkbox"
        id={id}
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <label htmlFor={id}>{label}</label>
    </div>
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
          onSubmit?.();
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
          <span
            className="unsaved"
            id={`${id}-unsaved`}
            style={{ visibility: asking ? "visible" : "hidden" }}
          >
            Your changes are not saved.
          </span>
          {asking && (
            <Button kind="danger" onClick={onClose} aria-describedby={`${id}-unsaved`} autoFocus>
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
    <div className="empty">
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
            <IconButton label="Dismiss message" onClick={() => dismiss(m.id)}>
              <X size={16} aria-hidden />
            </IconButton>
          </div>
        ))}
      </div>
    </>
  );
}

export function useTitle(title: string) {
  useEffect(() => {
    document.title = title ? `${title} | Reporter` : "Reporter";
  }, [title]);
}
