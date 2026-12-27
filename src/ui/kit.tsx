import {
  AppWindow,
  Cable,
  Container,
  Eye,
  EyeOff,
  Folder,
  FolderTree,
  Globe,
  Monitor,
  MonitorCog,
  MonitorSmartphone,
  Network,
  ScreenShare,
  SquareChevronRight,
  Terminal,
  X,
} from "lucide-react";
import {
  type CSSProperties,
  type InputHTMLAttributes,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import type { Node, Protocol, Secret } from "../lib/types";

type ButtonProps = {
  children: ReactNode;
  onClick?: (e: React.MouseEvent) => void;
  tone?: "primary" | "danger" | "quiet";
  large?: boolean;
  disabled?: boolean;
  type?: "button" | "submit";
  title?: string;
  autoFocus?: boolean;
};
export function Button({ children, tone, large, type = "button", ...rest }: ButtonProps) {
  return (
    <button data-focus={rest.autoFocus} type={type} className={`btn ${tone ?? ""} ${large ? "large" : ""}`} {...rest}>
      {children}
    </button>
  );
}

type IconButtonProps = {
  label: string;
  children: ReactNode;
  onClick?: (e: React.MouseEvent) => void;
  on?: boolean;
  small?: boolean;
  disabled?: boolean;
};
export function IconButton({ label, children, on, small, ...rest }: IconButtonProps) {
  return (
    <button
      type="button"
      className={`icon-btn ${on ? "on" : ""} ${small ? "small" : ""}`}
      aria-label={label}
      title={label}
      aria-pressed={on}
      {...rest}
    >
      {children}
    </button>
  );
}

export function Field({
  label,
  hint,
  error,
  children,
}: {
  label: string;
  hint?: ReactNode;
  error?: string;
  children: (id: string) => ReactNode;
}) {
  const id = useId();
  return (
    <div className="field">
      <label className="label" htmlFor={id}>
        {label}
      </label>
      {children(id)}
      {error ? (
        <div className="error" role="alert">
          {error}
        </div>
      ) : hint ? (
        <div className="hint">{hint}</div>
      ) : null}
    </div>
  );
}

type TextProps = {
  label: string;
  value: string;
  onChange: (value: string) => void;
  hint?: ReactNode;
  error?: string;
  mono?: boolean;
} & Pick<InputHTMLAttributes<HTMLInputElement>, "placeholder" | "autoFocus" | "type" | "list" | "disabled">;
export function TextField({ label, value, onChange, hint, error, mono, ...rest }: TextProps) {
  return (
    <Field label={label} hint={hint} error={error}>
      {(id) => (
        <input
          id={id}
          className={`input ${mono ? "mono" : ""}`}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          data-focus={rest.autoFocus}
          {...rest}
        />
      )}
    </Field>
  );
}

type NumberProps = {
  label: string;
  value: number | null;
  onChange: (value: number | null) => void;
  hint?: string;
  placeholder?: string;
  min?: number;
  max?: number;
};
export function NumberField({ label, value, onChange, hint, placeholder, min = 0, max = 65535 }: NumberProps) {
  return (
    <Field label={label} hint={hint}>
      {(id) => (
        <input
          id={id}
          className="input"
          inputMode="numeric"
          value={value ?? ""}
          placeholder={placeholder}
          onChange={(e) => {
            const digits = e.target.value.replace(/\D/g, "");
            onChange(digits ? Math.min(max, Number(digits)) : null);
          }}
          onBlur={() => value !== null && value < min && onChange(min)}
        />
      )}
    </Field>
  );
}

type Option = { value: string; label: string; disabled?: boolean };
type SelectProps = {
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: Option[];
  hint?: ReactNode;
};
export function SelectField({ label, value, onChange, options, hint }: SelectProps) {
  return (
    <Field label={label} hint={hint}>
      {(id) => (
        <select id={id} className="select" value={value} onChange={(e) => onChange(e.target.value)}>
          {options.map((o) => (
            <option key={o.value} value={o.value} disabled={o.disabled}>
              {o.label}
            </option>
          ))}
        </select>
      )}
    </Field>
  );
}

type AreaProps = {
  label: string;
  value: string;
  onChange: (value: string) => void;
  hint?: ReactNode;
  mono?: boolean;
  rows?: number;
  placeholder?: string;
};
export function TextArea({ label, value, onChange, hint, mono, rows = 4, placeholder }: AreaProps) {
  return (
    <Field label={label} hint={hint}>
      {(id) => (
        <textarea
          id={id}
          className={`textarea ${mono ? "mono" : ""}`}
          rows={rows}
          value={value}
          placeholder={placeholder}
          spellCheck={!mono}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </Field>
  );
}

export function Switch({
  label,
  hint,
  checked,
  onChange,
}: {
  label: string;
  hint?: ReactNode;
  checked: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <button type="button" role="switch" aria-checked={checked} className="switch" onClick={() => onChange(!checked)}>
      <span className="track" />
      <span className="text">
        <span>{label}</span>
        {hint && <span className="hint">{hint}</span>}
      </span>
    </button>
  );
}

export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
  wide,
}: {
  label: string;
  value: T;
  options: { value: T; label: string }[];
  onChange: (value: T) => void;
  /** Takes the whole width, with equal parts. */
  wide?: boolean;
}) {
  return (
    <div className={`segmented ${wide ? "wide" : ""}`} role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.value} type="button" aria-pressed={o.value === value} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

type SecretProps = {
  label: string;
  value: Secret;
  onChange: (value: Secret) => void;
  hint?: ReactNode;
  area?: boolean;
  placeholder?: string;
  onReveal?: () => Promise<string | undefined>;
  autoFocus?: boolean;
};
/** Shows only whether something is stored. Typing replaces it, and clearing the field removes it. */
export function SecretField({ label, value, onChange, hint, area, placeholder, onReveal, autoFocus }: SecretProps) {
  const [shown, setShown] = useState(false);
  const stored = value.$secret === true;
  const text = typeof value.$secret === "string" ? value.$secret : "";
  const shared = {
    value: text,
    placeholder: stored ? "Stored" : placeholder,
    autoComplete: "new-password",
    spellCheck: false,
    onChange: (e: { target: { value: string } }) => onChange({ $secret: e.target.value }),
  };
  const reveal = async () => {
    if (stored && onReveal) {
      const plain = await onReveal();
      if (plain === undefined) return;
      onChange({ $secret: plain });
      setShown(true);
    } else setShown(!shown);
  };
  return (
    <Field label={label} hint={hint}>
      {(id) => (
        <div className="with-button">
          {area ? (
            <textarea
              id={id}
              className="textarea mono"
              rows={4}
              {...shared}
              style={shown || !text ? undefined : ({ WebkitTextSecurity: "disc" } as CSSProperties)}
            />
          ) : (
            <input
              id={id}
              className="input"
              type={shown ? "text" : "password"}
              autoFocus={autoFocus}
              data-focus={autoFocus}
              {...shared}
            />
          )}
          {(text || (stored && onReveal)) && (
            <IconButton label={shown && text ? "Hide" : "Show"} onClick={reveal}>
              {shown && text ? <EyeOff size={15} /> : <Eye size={15} />}
            </IconButton>
          )}
          {stored && (
            <IconButton label={`Remove the stored ${label.toLowerCase()}`} onClick={() => onChange({ $secret: false })}>
              <X size={15} />
            </IconButton>
          )}
        </div>
      )}
    </Field>
  );
}

const ICONS: Record<Protocol, typeof Terminal> = {
  ssh: Terminal,
  sftp: FolderTree,
  rdp: Monitor,
  vnc: ScreenShare,
  telnet: Network,
  serial: Cable,
  local: SquareChevronRight,
  web: Globe,
  app: AppWindow,
  guacamole: MonitorSmartphone,
  proxmox: MonitorCog,
  container: Container,
  hyperv: MonitorCog,
};
export function ProtocolIcon({ protocol, size = 14 }: { protocol: Protocol; size?: number }) {
  const Icon = ICONS[protocol];
  return <Icon size={size} />;
}

export type Glow = "lit" | "busy" | "failed" | "";
export function Arch({
  node,
  glow = "",
  big,
}: {
  node: Pick<Node, "protocol" | "color" | "kind">;
  glow?: Glow;
  big?: boolean;
}) {
  return (
    <span
      className={`arch ${glow} ${big ? "big" : ""}`}
      data-color={node.color && !glow ? "" : undefined}
      style={{ "--tint": node.color ?? undefined } as CSSProperties}
    >
      {node.kind === "folder" ? (
        <Folder size={big ? 18 : 12} />
      ) : (
        <ProtocolIcon protocol={node.protocol} size={big ? 18 : 12} />
      )}
    </span>
  );
}

/** A native modal: the browser traps the focus and closes it with Escape. */
export function Modal({ children, onClose, label }: { children: ReactNode; onClose: () => void; label: string }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    const before = document.activeElement;
    if (!dialog?.open) dialog?.showModal();
    // Opening moves the focus to the first control, whatever `autoFocus` said before.
    dialog?.querySelector<HTMLElement>("[data-focus=true]")?.focus();
    return () => {
      dialog?.close();
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    };
  }, []);
  return (
    <dialog
      ref={ref}
      aria-label={label}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onKeyDown={(e) => e.stopPropagation()}
      onMouseDown={(e) => {
        if (e.target === ref.current) onClose();
      }}
    >
      {children}
    </dialog>
  );
}

export const Empty = ({ children }: { children: ReactNode }) => <div className="empty">{children}</div>;
