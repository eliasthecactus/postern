import {
  ChevronRight,
  Copy,
  Folder as FolderIcon,
  FolderOpen,
  KeyRound,
  PanelRight,
  Play,
  RefreshCw,
  Save,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { errorOf } from "../lib/bridge";
import {
  copySecret,
  isTrusted,
  launch,
  type Row,
  refresh,
  rowsOf,
  saveAsConnection,
  search,
  searchable,
  secretServers,
  toggle,
  useSecrets,
} from "../lib/secrets";
import { getStore, useStore } from "../lib/store";
import type { Provider, SecretSummary } from "../lib/types";
import { IconButton } from "../ui/kit";
import { type MenuItem, openMenu } from "../ui/menu";

function secretMenu(provider: Provider, secret: SecretSummary): MenuItem[] {
  const go = (label: string, options: Parameters<typeof launch>[2], icon?: React.ReactNode): MenuItem => ({
    label,
    icon,
    run: () => void launch(provider.id, secret, options),
  });
  return [
    go("Connect", {}, <Play size={14} />),
    getStore().active !== null && {
      label: "Open in a split",
      icon: <PanelRight size={14} />,
      run: () => void launch(provider.id, secret, {}, "right"),
    },
    null,
    go("Connect with SSH", { protocol: "ssh" }),
    go("Connect with RDP", { protocol: "rdp" }),
    go("Browse files", { protocol: "ssh", files: true }),
    go("Connect through the proxy", { proxy: true }),
    null,
    {
      label: "Copy password",
      icon: <Copy size={14} />,
      run: () => void copySecret(provider.id, secret.id, "password"),
    },
    { label: "Copy user name", run: () => void copySecret(provider.id, secret.id, "username") },
    null,
    {
      label: "Save as a connection…",
      icon: <Save size={14} />,
      run: () => void saveAsConnection(provider, secret),
    },
  ];
}

/** The folders of every Secret Server, below the connections. */
export function Secrets() {
  const doc = useStore((s) => s.doc);
  const filter = useStore((s) => s.filter);
  const state = useSecrets();
  const box = useRef<HTMLDivElement>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [found, setFound] = useState<{ query: string; by: Record<string, SecretSummary[] | string> }>({
    query: "",
    by: {},
  });
  const providers = useMemo(() => secretServers(doc), [doc]);
  const query = searchable(filter) ? filter.trim() : "";

  // Only those that someone has opened already. The filter is for connections in the first place.
  const asked = providers.filter((p) => state.shelves[p.id] && isTrusted(p, state.chosen)).map((p) => p.id);
  const all = asked.join();
  useEffect(() => {
    if (!query || !all) return setFound({ query: "", by: {} });
    let over = false;
    const timer = setTimeout(async () => {
      const lists = await Promise.all(
        all.split(",").map(async (id) => {
          const list = await search(id, query).catch((e) => errorOf(e).message);
          return [id, list ?? "The sign-in has ended. Refresh to sign in again."] as const;
        }),
      );
      if (!over) setFound({ query, by: Object.fromEntries(lists) });
    }, 250);
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [query, all]);

  const rows = useMemo(
    () => providers.flatMap((p) => rowsOf(p, state, query && found.query ? found.by[p.id] : undefined)),
    [providers, state, found, query],
  );
  if (!providers.length) return null;

  const act = (row: Row) => {
    if (row.kind === "provider") toggle(row.provider);
    else if (row.kind === "folder") toggle(row.provider, row.id);
    else if (row.kind === "secret") void launch(row.provider, row.secret);
  };
  const onKey = (e: React.KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const at = rows.findIndex((r) => r.key === selected);
    const row = rows[at];
    const go = (i: number) => {
      const next = Math.max(0, Math.min(rows.length - 1, i));
      setSelected(rows[next].key);
      box.current?.children[next]?.scrollIntoView({ block: "nearest" });
    };
    const isOpen = row && "open" in row && row.open;
    if (e.key === "ArrowDown") go(at + 1);
    else if (e.key === "ArrowUp") go(at < 0 ? rows.length - 1 : at - 1);
    else if (e.key === "ArrowRight" && row && "open" in row) isOpen ? go(at + 1) : act(row);
    else if (e.key === "ArrowLeft" && row)
      isOpen ? act(row) : go(rows.findLastIndex((r, i) => i < at && r.depth < row.depth));
    else if (e.key === "Enter" && row) act(row);
    else return;
    e.preventDefault();
  };

  return (
    <div ref={box} className="secrets" role="tree" aria-label="Secrets" tabIndex={0} onKeyDown={onKey}>
      {rows.map((row) => {
        const busy = state.busy.includes(row.key);
        const name = row.kind === "secret" ? row.secret.name : row.kind === "note" ? row.text : row.name;
        const provider = providers.find((p) => p.id === row.provider)!;
        const secret = row.kind === "secret" ? row.secret : null;
        return (
          <div
            key={row.key}
            role="treeitem"
            aria-level={row.depth + 1}
            aria-selected={row.key === selected}
            aria-expanded={"open" in row ? row.open : undefined}
            aria-disabled={row.kind === "note" || undefined}
            tabIndex={-1}
            className={`tree-row ${row.key === selected ? "selected" : ""}`}
            style={{ "--depth": row.depth } as React.CSSProperties}
            data-off={row.kind === "note" || (secret && !secret.launch) || undefined}
            title={secret ? [secret.name, secret.kind, secret.path].filter(Boolean).join("\n") : name}
            onClick={() => {
              setSelected(row.key);
              box.current?.focus();
              if ("open" in row) act(row);
            }}
            onDoubleClick={() => secret && act(row)}
            onContextMenu={(e) => {
              setSelected(row.key);
              if (secret) openMenu(e, secretMenu(provider, secret));
              else if (row.kind === "provider")
                openMenu(e, [
                  { label: "Refresh", icon: <RefreshCw size={14} />, run: () => void refresh(row.provider) },
                ]);
            }}
          >
            {"open" in row && <ChevronRight size={14} className={`chevron ${row.open ? "open" : ""}`} />}
            {row.kind !== "note" && (
              <span className="folder">
                {row.kind === "provider" ? (
                  <ShieldCheck size={15} />
                ) : row.kind === "secret" ? (
                  <KeyRound size={14} />
                ) : row.open ? (
                  <FolderOpen size={15} />
                ) : (
                  <FolderIcon size={15} />
                )}
              </span>
            )}
            <span className="name ellipsis">{name}</span>
            {secret && query && <span className="detail ellipsis">{secret.path}</span>}
            {(row.kind === "provider" || busy) && (
              <IconButton
                label={row.kind === "provider" ? `Refresh ${name}` : "Asking Secret Server"}
                small
                onClick={(e) => {
                  e.stopPropagation();
                  if (row.kind === "provider") void refresh(row.provider);
                }}
              >
                <RefreshCw size={12} className={busy ? "turning" : ""} />
              </IconButton>
            )}
          </div>
        );
      })}
    </div>
  );
}
