import { invoke } from "@tauri-apps/api/core";
import {
  ArrowDownToLine,
  ArrowUpCircle,
  ClipboardList,
  Clock,
  Copy,
  FileClock,
  Fingerprint,
  HardDrive,
  KeyRound,
  Palette,
  Pencil,
  Play,
  Plus,
  ShieldCheck,
  SquareTerminal,
  Trash2,
  Upload,
  Users,
  X,
} from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { call, errorOf, inApp } from "../lib/bridge";
import { duration, when } from "../lib/format";
import { keyHint } from "../lib/keys";
import { emptyLogin, newCredential, newProvider, PROTOCOLS, PROVIDERS } from "../lib/model";
import { openLink, pickFile, pickFolder, pickSave } from "../lib/platform";
import { secretServers } from "../lib/secrets";
import { mayEdit, nameOf } from "../lib/shares";
import {
  ask,
  attempt,
  copyText,
  deleteItems,
  onTop,
  open,
  patchSettings,
  reloadStatus,
  type Section,
  saveItem,
  setStore,
  toast,
  useStore,
  useUi,
} from "../lib/store";
import { SCHEMES } from "../lib/themes";
import { pathOf } from "../lib/tree";
import type {
  Credential,
  Doc,
  ImportPreview,
  Provider,
  ProviderKind,
  Settings as SettingsType,
  Snippet,
  UiSettings,
} from "../lib/types";
import { checkForUpdate, installUpdate, restart, useUpdate } from "../lib/update";
import {
  Arch,
  Button,
  IconButton,
  Modal,
  NumberField,
  SecretField,
  Segmented,
  SelectField,
  Switch,
  TextArea,
  TextField,
} from "../ui/kit";
import { fontStack } from "../views/TerminalView";
import { Backups } from "./Backups";
import { LoginFields, PamFields } from "./Editor";
import { strength } from "./LockScreen";
import { RecordingsPage } from "./Recordings";
import { ShareField, Shares, ShareTag } from "./Shares";
import { TrashPage } from "./Trash";

const NAV: { group: string; items: { id: Section; label: string; icon: typeof Palette }[] }[] = [
  {
    group: "Vault",
    items: [
      { id: "shares", label: "Shared vaults", icon: Users },
      { id: "credentials", label: "Credentials", icon: KeyRound },
      { id: "providers", label: "PAM and passwords", icon: ShieldCheck },
      { id: "snippets", label: "Snippets", icon: ClipboardList },
      { id: "hosts", label: "Known hosts", icon: Fingerprint },
      { id: "history", label: "History", icon: Clock },
      { id: "recordings", label: "Recordings", icon: FileClock },
      { id: "trash", label: "Trash", icon: Trash2 },
      { id: "transfer", label: "Import and export", icon: Upload },
    ],
  },
  {
    group: "Settings",
    items: [
      { id: "appearance", label: "Appearance", icon: Palette },
      { id: "terminal", label: "Sessions", icon: SquareTerminal },
      { id: "security", label: "Security", icon: ShieldCheck },
      { id: "vault", label: "Vault file", icon: HardDrive },
      { id: "updates", label: "Updates", icon: ArrowUpCircle },
    ],
  },
];

export function SettingsPage() {
  const section = useStore((s) => s.section);
  const doc = useStore((s) => s.doc);
  const settings = useStore((s) => s.settings);
  if (!section || !doc || !settings) return null;
  const close = () => setStore({ section: null });
  const wide = ["hosts", "history"].includes(section);
  return (
    <div
      className="page"
      onKeyDown={(e) => {
        if (e.key === "Escape") close();
      }}
    >
      <nav aria-label="Settings">
        {NAV.map(({ group, items }) => (
          <div key={group} style={{ display: "contents" }}>
            <div className="group-label">{group}</div>
            {items.map(({ id, label, icon: Icon }) => (
              <button
                key={id}
                type="button"
                aria-current={id === section ? "page" : undefined}
                onClick={() => setStore({ section: id })}
              >
                <Icon size={15} />
                {label}
              </button>
            ))}
          </div>
        ))}
      </nav>
      <div className="sheet">
        <div className={`inner ${wide ? "wide" : ""}`} key={section}>
          <Body section={section} doc={doc} settings={settings} onClose={close} />
        </div>
      </div>
    </div>
  );
}

function Body({
  section,
  doc,
  settings,
  onClose,
}: {
  section: Section;
  doc: Doc;
  settings: SettingsType;
  onClose: () => void;
}) {
  const title = (text: string, about?: ReactNode, action?: ReactNode) => (
    <div className="title">
      <div className="grow">
        <h1>{text}</h1>
        {about && <p className="muted">{about}</p>}
      </div>
      {action}
      <IconButton label="Close settings" onClick={onClose}>
        <X size={17} />
      </IconButton>
    </div>
  );
  switch (section) {
    case "shares":
      return <Shares doc={doc} title={title} />;
    case "credentials":
      return <Credentials doc={doc} title={title} />;
    case "providers":
      return <Providers doc={doc} title={title} />;
    case "snippets":
      return <Snippets doc={doc} title={title} />;
    case "hosts":
      return <Hosts doc={doc} title={title} />;
    case "history":
      return <History doc={doc} title={title} />;
    case "recordings":
      return <RecordingsPage title={title} />;
    case "trash":
      return <TrashPage doc={doc} title={title} />;
    case "transfer":
      return <ImportExport doc={doc} title={title} />;
    case "appearance":
      return <Appearance title={title} />;
    case "terminal":
      return <Sessions settings={settings} title={title} />;
    case "security":
      return <Security settings={settings} title={title} />;
    case "vault":
      return <VaultFile title={title} />;
    case "updates":
      return <Updates title={title} />;
  }
}
type Title = (text: string, about?: ReactNode, action?: ReactNode) => ReactNode;

async function remove(collection: string, item: { id: string; name: string }, message?: string) {
  if ((await ask({ title: `Delete ${item.name}?`, message, confirm: "Delete", danger: true })) !== null)
    await deleteItems(collection, [item.id], item.name);
}

type SheetProps<T> = {
  label: string;
  initial: T;
  onClose: () => void;
  collection: Parameters<typeof saveItem>[0];
  valid: (item: T) => string | null;
  /** The shared vault it belongs to, if we may not change anything there. */
  locked?: string;
  children: (item: T, change: (patch: Partial<T>) => void) => ReactNode;
};
/** The frame every small editor shares. */
function ItemSheet<T extends { id: string }>({
  label,
  initial,
  onClose,
  collection,
  valid,
  locked,
  children,
}: SheetProps<T>) {
  const [item, setItem] = useState(initial);
  const [error, setError] = useState("");
  const save = async () => {
    const problem = valid(item);
    if (problem) return setError(problem);
    try {
      await saveItem(collection, onTop(collection, item, initial));
      onClose();
    } catch (e) {
      setError(errorOf(e).message);
    }
  };
  return (
    <Modal label={label} onClose={onClose}>
      <form
        className="dialog"
        style={{ width: 540 }}
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div className="head">
          <h2>{label}</h2>
        </div>
        <div className="content" style={{ maxHeight: "66vh" }}>
          {locked && <p className="note">You may use what is in {locked}, but not change it.</p>}
          <fieldset disabled={!!locked}>{children(item, (patch) => setItem((old) => ({ ...old, ...patch })))}</fieldset>
        </div>
        <div className="actions">
          <span className="grow" role="alert" style={{ color: "var(--bad)" }}>
            {error}
          </span>
          <Button onClick={onClose}>{locked ? "Close" : "Cancel"}</Button>
          {!locked && (
            <Button type="submit" tone="primary">
              Save
            </Button>
          )}
        </div>
      </form>
    </Modal>
  );
}

const lockedIn = (doc: Doc, item: { share: string | null }) =>
  mayEdit(doc, item.share) ? undefined : nameOf(doc, item.share);

const forEveryone = (doc: Doc, item: { share: string | null }) =>
  item.share ? ` It goes for everyone in ${nameOf(doc, item.share)}.` : "";

// Credentials

function Credentials({ doc, title }: { doc: Doc; title: Title }) {
  const [editing, setEditing] = useState<Credential | null>(null);
  const uses = (id: string) =>
    doc.nodes.filter((n) => {
      const logins = [n.auth, n.ownAuth, n.platform?.auth, n.platform?.ownAuth];
      return logins.some((a) => a?.mode === "saved" && a.credentialId === id) || n.rdp.gateway.credentialId === id;
    }).length;
  const generate = async () => {
    const name = await ask({
      title: "Create an SSH key",
      message: "An Ed25519 key pair. The private half stays in the vault.",
      confirm: "Create",
      input: { label: "Name", value: "" },
    });
    if (!name) return;
    const key = await attempt(() =>
      call<{ publicKey: string }>("key.generate", { name, username: "", algorithm: "ed25519" }),
    );
    if (key)
      await copyText(key.publicKey, "The public key is on the clipboard. Add it to the server's authorized_keys.");
  };
  return (
    <>
      {title(
        "Credentials",
        "One login for many connections. Change it here and it changes everywhere.",
        <>
          <Button onClick={generate}>Create SSH key</Button>
          <Button tone="primary" onClick={() => setEditing(newCredential())}>
            <Plus size={14} />
            New credential
          </Button>
        </>,
      )}
      {doc.credentials.length ? (
        <div className="list">
          {doc.credentials
            .toSorted((a, b) => a.name.localeCompare(b.name))
            .map((c) => {
              const { source } = c;
              const what =
                source.type === "pam"
                  ? `${source.label || source.secretId} from ${doc.providers.find((p) => p.id === source.providerId)?.name ?? "a missing provider"}`
                  : [source.domain && `${source.domain}\\`, source.username].join("") || "No user name";
              const has =
                source.type === "login"
                  ? [
                      source.password.$secret && "password",
                      source.privateKey.$secret && "key",
                      source.totp.$secret && "one-time codes",
                    ]
                      .filter(Boolean)
                      .join(", ")
                  : "";
              const n = uses(c.id);
              return (
                <div key={c.id} className="list-row">
                  <KeyRound size={16} className="icon" />
                  <div className="grow">
                    <div className="ellipsis">
                      {c.name} <ShareTag doc={doc} share={c.share} />
                    </div>
                    <div className="faint ellipsis">
                      {what}
                      {has && ` · ${has}`}
                      {n > 0 && ` · used by ${n}`}
                    </div>
                  </div>
                  {source.type === "login" && source.privateKey.$secret && (
                    <IconButton
                      label="Copy the public key"
                      onClick={() =>
                        attempt(async () =>
                          copyText(await call("key.public", { credentialId: c.id }), "Public key copied."),
                        )
                      }
                    >
                      <Copy size={15} />
                    </IconButton>
                  )}
                  <IconButton label={`Edit ${c.name}`} onClick={() => setEditing(c)}>
                    <Pencil size={15} />
                  </IconButton>
                  {mayEdit(doc, c.share) && (
                    <IconButton
                      label={`Delete ${c.name}`}
                      onClick={() =>
                        remove(
                          "credentials",
                          c,
                          (n ? `${n} connections use it and will ask for a login instead.` : "") + forEveryone(doc, c),
                        )
                      }
                    >
                      <Trash2 size={15} />
                    </IconButton>
                  )}
                </div>
              );
            })}
        </div>
      ) : (
        <p className="note">No credentials yet.</p>
      )}
      {editing && (
        <ItemSheet
          label={editing.id ? `Edit ${editing.name}` : "New credential"}
          initial={editing}
          collection="credentials"
          locked={lockedIn(doc, editing)}
          onClose={() => setEditing(null)}
          valid={(c) => (c.name.trim() ? null : "Enter a name.")}
        >
          {(c, change) => (
            <>
              <TextField label="Name" autoFocus value={c.name} onChange={(name) => change({ name })} />
              <ShareField doc={doc} value={c.share} onChange={(share) => change({ share })} />
              <Segmented
                label="Where the login is kept"
                value={c.source.type}
                options={[
                  { value: "login", label: "In this vault" },
                  { value: "pam", label: "In a PAM system" },
                ]}
                onChange={(type) =>
                  type !== c.source.type &&
                  change({
                    source:
                      type === "login"
                        ? { type, ...emptyLogin() }
                        : {
                            type,
                            providerId: doc.providers.find((p) => !c.share || p.share === c.share)?.id ?? "",
                            secretId: "",
                            label: "",
                            username: "",
                            domain: "",
                            proxy: false,
                          },
                  })
                }
              />
              {c.source.type === "login" ? (
                <LoginFields
                  login={c.source}
                  change={(patch) => change({ source: { ...c.source, ...patch } as Credential["source"] })}
                  reveal={
                    c.id
                      ? (path) =>
                          attempt(() =>
                            call("secret.reveal", { collection: "credentials", id: c.id, path: `source.${path}` }),
                          )
                      : undefined
                  }
                />
              ) : (
                <PamFields
                  doc={doc}
                  share={c.share}
                  secret={c.source}
                  change={(patch) => change({ source: { ...c.source, ...patch } as Credential["source"] })}
                />
              )}
              <TextArea label="Notes" rows={2} value={c.notes} onChange={(notes) => change({ notes })} />
            </>
          )}
        </ItemSheet>
      )}
    </>
  );
}

// PAM providers

/** Launches from the website of Secret Server, which are for Delinea's own launcher otherwise. */
function WebsiteLinks() {
  const [on, setOn] = useState<boolean | null>(null);
  const change = (take?: boolean) =>
    attempt(async () => setOn(await invoke<boolean>("website_links", { take: take ?? null })));
  // biome-ignore lint/correctness/useExhaustiveDependencies: asks once
  useEffect(() => void change(), []);
  if (on === null) return null;
  return (
    <Switch
      label="Open launches from the Secret Server website here"
      hint="Takes them over from Delinea's launcher, until you turn this off. Postern shows you the secret first, and connects when you say so."
      checked={on}
      onChange={(on) => void change(on)}
    />
  );
}

function Providers({ doc, title }: { doc: Doc; title: Title }) {
  const [editing, setEditing] = useState<Provider | null>(null);
  const [testing, setTesting] = useState<string | null>(null);
  const test = async (p: Provider) => {
    setTesting(p.id);
    const text = await attempt(() => call<string>("provider.test", { id: p.id }));
    if (text) toast(text, "ok");
    setTesting(null);
  };
  return (
    <>
      {title(
        "PAM and password managers",
        "Logins are fetched the moment you connect and are never written to your vault.",
        <Button tone="primary" onClick={() => setEditing(newProvider("secretServer"))}>
          <Plus size={14} />
          Add
        </Button>,
      )}
      {doc.providers.length ? (
        <div className="list">
          {doc.providers.map((p) => (
            <div key={p.id} className="list-row">
              <ShieldCheck size={16} className="icon" />
              <div className="grow">
                <div className="ellipsis">
                  {p.name} <ShareTag doc={doc} share={p.share} />
                </div>
                <div className="faint ellipsis">
                  {PROVIDERS[p.kind].label}
                  {p.url && ` · ${p.url}`}
                </div>
              </div>
              <Button disabled={testing !== null} onClick={() => test(p)}>
                {testing === p.id ? "Testing" : "Test"}
              </Button>
              <IconButton label={`Edit ${p.name}`} onClick={() => setEditing(p)}>
                <Pencil size={15} />
              </IconButton>
              {mayEdit(doc, p.share) && (
                <IconButton
                  label={`Delete ${p.name}`}
                  onClick={() =>
                    remove(
                      "providers",
                      p,
                      `Connections that take their login from it will fail until you choose another one.${forEveryone(doc, p)}`,
                    )
                  }
                >
                  <Trash2 size={15} />
                </IconButton>
              )}
            </div>
          ))}
        </div>
      ) : (
        <p className="note">
          Works with Delinea Secret Server and Platform, CyberArk, HashiCorp Vault, OpenBao, 1Password and Bitwarden.
        </p>
      )}
      {inApp && secretServers(doc).length > 0 && <WebsiteLinks />}
      {editing && (
        <ItemSheet
          label={editing.id ? `Edit ${editing.name}` : "Add a provider"}
          initial={editing}
          collection="providers"
          locked={editing.ownLogin ? undefined : lockedIn(doc, editing)}
          onClose={() => setEditing(null)}
          valid={(p) =>
            !p.name.trim()
              ? "Enter a name."
              : PROVIDERS[p.kind].urlHint && !/^https?:\/\//.test(p.url)
                ? "Enter the full address, starting with https://."
                : null
          }
        >
          {(p, change) => (
            <>
              {lockedIn(doc, editing) && (
                <p className="note">
                  Enter your own account here. It stays in your vault. The rest belongs to {lockedIn(doc, editing)}, and
                  you may not change it.
                </p>
              )}
              <ProviderFields provider={p} change={change} fresh={!editing.id} />
              <ShareField
                doc={doc}
                value={p.share}
                onChange={(share) => change({ share, ownLogin: !!share && (p.share ? p.ownLogin : true) })}
              />
              {p.share && (
                <Switch
                  label="Everyone signs in with their own account"
                  hint="Your account then stays in your vault. Otherwise everyone uses the one that is entered here."
                  checked={p.ownLogin}
                  onChange={(ownLogin) => change({ ownLogin })}
                />
              )}
            </>
          )}
        </ItemSheet>
      )}
    </>
  );
}

function ProviderFields({
  provider: p,
  change,
  fresh,
}: {
  provider: Provider;
  change: (patch: Partial<Provider>) => void;
  fresh: boolean;
}) {
  const info = PROVIDERS[p.kind];
  const [advanced, setAdvanced] = useState(!!p.caPem || !!p.namespace);
  const http = !!info.urlHint;
  const password =
    p.kind === "cyberarkPvwa" ||
    (p.kind === "secretServer" && p.method === "password") ||
    (p.kind === "hashicorpVault" && ["userpass", "ldap"].includes(p.method));
  const token = (p.kind === "secretServer" || p.kind === "hashicorpVault") && p.method === "token";
  const client = p.kind === "delineaPlatform" || (p.kind === "hashicorpVault" && p.method === "approle");
  return (
    <>
      {fresh && (
        <SelectField
          label="Kind"
          value={p.kind}
          options={(Object.keys(PROVIDERS) as ProviderKind[]).map((k) => ({ value: k, label: PROVIDERS[k].label }))}
          onChange={(kind) => {
            const { name, method } = newProvider(kind as ProviderKind);
            change({ kind: kind as ProviderKind, name: p.name === info.label ? name : p.name, method });
          }}
        />
      )}
      <TextField label="Name" value={p.name} onChange={(name) => change({ name })} />
      {http && (
        <TextField label="Address" mono placeholder={info.urlHint} value={p.url} onChange={(url) => change({ url })} />
      )}
      {info.methods.length > 0 && (
        <SelectField
          label="Sign in with"
          value={p.method}
          options={info.methods}
          onChange={(method) => change({ method })}
        />
      )}
      {password && (
        <>
          <div className={p.kind === "secretServer" ? "grid-2" : ""}>
            <TextField label="User name" value={p.username} onChange={(username) => change({ username })} />
            {p.kind === "secretServer" && (
              <TextField label="Domain (optional)" value={p.domain} onChange={(domain) => change({ domain })} />
            )}
          </div>
          <SecretField
            label="Password"
            placeholder="Leave empty to be asked"
            hint="Left empty, you are asked once per unlock and nothing is stored."
            value={p.password}
            onChange={(value) => change({ password: value })}
          />
          {p.kind !== "hashicorpVault" && (
            <Switch
              label="Ask for a one-time code when signing in"
              checked={p.askOtp}
              onChange={(askOtp) => change({ askOtp })}
            />
          )}
        </>
      )}
      {token && <SecretField label="Token" value={p.token} onChange={(value) => change({ token: value })} />}
      {client && (
        <>
          <TextField
            label={p.kind === "hashicorpVault" ? "Role ID" : "Service user (client ID)"}
            mono
            value={p.clientId}
            onChange={(clientId) => change({ clientId })}
          />
          <SecretField
            label={p.kind === "hashicorpVault" ? "Secret ID" : "Client secret"}
            value={p.clientSecret}
            onChange={(clientSecret) => change({ clientSecret })}
          />
        </>
      )}
      {p.kind === "hashicorpVault" && (
        <TextField
          label="Mount of the key/value engine"
          mono
          placeholder="secret"
          value={p.scope}
          onChange={(scope) => change({ scope })}
        />
      )}
      {p.kind === "cyberarkCcp" && (
        <div className="grid-2">
          <TextField label="Application ID" value={p.clientId} onChange={(clientId) => change({ clientId })} />
          <TextField label="Safe" value={p.scope} onChange={(scope) => change({ scope })} />
        </div>
      )}
      {p.kind === "onePassword" && (
        <>
          <p className="note">
            Uses the official <code>op</code> command-line tool. Turn on its integration in the 1Password app, or enter
            a service account token.
          </p>
          <TextField
            label="Account (optional)"
            placeholder="example.1password.com"
            value={p.scope}
            onChange={(scope) => change({ scope })}
          />
          <SecretField
            label="Service account token (optional)"
            value={p.token}
            onChange={(value) => change({ token: value })}
          />
        </>
      )}
      {p.kind === "bitwarden" && (
        <>
          <p className="note">
            Uses the official <code>bw</code> command-line tool. Sign in with <code>bw login</code> once, then Postern
            unlocks it when needed.
          </p>
          <SecretField
            label="Master password"
            placeholder="Leave empty to be asked"
            value={p.password}
            onChange={(value) => change({ password: value })}
          />
        </>
      )}
      {(p.kind === "secretServer" || p.kind === "delineaPlatform" || p.kind === "cyberarkPvwa") && (
        <Switch
          label="Check secrets in when the session ends"
          checked={p.autoCheckIn}
          onChange={(autoCheckIn) => change({ autoCheckIn })}
        />
      )}
      {http && !advanced && (
        <div>
          <Button tone="quiet" onClick={() => setAdvanced(true)}>
            Private CA and more
          </Button>
        </div>
      )}
      {http && advanced && (
        <>
          {p.kind === "hashicorpVault" && (
            <TextField
              label="Namespace (optional)"
              mono
              value={p.namespace}
              onChange={(namespace) => change({ namespace })}
            />
          )}
          {p.kind === "delineaPlatform" && (
            <TextField
              label="Secret Server address (optional)"
              mono
              hint="Found through the platform when left empty."
              value={p.scope}
              onChange={(scope) => change({ scope })}
            />
          )}
          <TextArea
            label="Certificate of a private CA (optional)"
            mono
            placeholder="-----BEGIN CERTIFICATE-----"
            value={p.caPem}
            onChange={(caPem) => change({ caPem })}
          />
        </>
      )}
    </>
  );
}

// Snippets, hosts, history

function Snippets({ doc, title }: { doc: Doc; title: Title }) {
  const [editing, setEditing] = useState<Snippet | null>(null);
  const blank: Snippet = { id: "", name: "", body: "", tags: [], sendEnter: true, share: null, updatedAt: 0 };
  return (
    <>
      {title(
        "Snippets",
        "Commands you type often, one click away in the bar below every terminal.",
        <>
          <Button onClick={() => setStore({ runner: { ids: [], body: "" } })}>Run on many servers…</Button>
          <Button tone="primary" onClick={() => setEditing(blank)}>
            <Plus size={14} />
            New snippet
          </Button>
        </>,
      )}
      {doc.snippets.length ? (
        <div className="list">
          {doc.snippets.map((s) => (
            <div key={s.id} className="list-row">
              <ClipboardList size={16} className="icon" />
              <div className="grow">
                <div className="ellipsis">
                  {s.name} <ShareTag doc={doc} share={s.share} />
                </div>
                <div className="faint ellipsis mono">{s.body}</div>
              </div>
              <IconButton
                label={`Run ${s.name} on many servers`}
                onClick={() => setStore({ runner: { ids: [], body: s.body } })}
              >
                <Play size={15} />
              </IconButton>
              <IconButton label={`Edit ${s.name}`} onClick={() => setEditing(s)}>
                <Pencil size={15} />
              </IconButton>
              {mayEdit(doc, s.share) && (
                <IconButton
                  label={`Delete ${s.name}`}
                  onClick={() => remove("snippets", s, forEveryone(doc, s).trim() || undefined)}
                >
                  <Trash2 size={15} />
                </IconButton>
              )}
            </div>
          ))}
        </div>
      ) : (
        <p className="note">No snippets yet.</p>
      )}
      {editing && (
        <ItemSheet
          label={editing.id ? `Edit ${editing.name}` : "New snippet"}
          initial={editing}
          collection="snippets"
          locked={lockedIn(doc, editing)}
          onClose={() => setEditing(null)}
          valid={(s) => (!s.name.trim() ? "Enter a name." : !s.body ? "Enter the text to send." : null)}
        >
          {(s, change) => (
            <>
              <TextField label="Name" autoFocus value={s.name} onChange={(name) => change({ name })} />
              <TextArea
                label="Text"
                mono
                value={s.body}
                onChange={(body) => change({ body })}
                hint="{host}, {port}, {username}, {domain} and {name} are filled in from the connection. {ask:Service} asks you for a value first."
              />
              <Switch
                label="Press Enter afterwards"
                checked={s.sendEnter}
                onChange={(sendEnter) => change({ sendEnter })}
              />
              <ShareField doc={doc} value={s.share} onChange={(share) => change({ share })} />
            </>
          )}
        </ItemSheet>
      )}
    </>
  );
}

/** An authority that signs the keys of servers, so that nobody has to compare fingerprints. */
function Authority({ onClose }: { onClose: () => void }) {
  const [hosts, setHosts] = useState("");
  const [key, setKey] = useState("");
  const [error, setError] = useState("");
  return (
    <Modal label="Trust an authority" onClose={onClose}>
      <form
        className="dialog"
        style={{ width: 540 }}
        onSubmit={async (e) => {
          e.preventDefault();
          try {
            await call("host.trust", { hosts, key });
            onClose();
          } catch (e) {
            setError(errorOf(e).message);
          }
        }}
      >
        <div className="head">
          <h2>Trust an authority</h2>
          <p className="muted">
            Servers whose SSH host key it has signed are accepted without a question. It can vouch for every server that
            matches, so name only the ones it is responsible for.
          </p>
        </div>
        <div className="content">
          <TextField
            label="Hosts"
            mono
            autoFocus
            placeholder="*.example.com, !test.example.com"
            value={hosts}
            onChange={setHosts}
            hint="Separated by commas. * stands for any text, and ! leaves something out."
          />
          <TextArea
            label="Public key of the authority"
            mono
            rows={3}
            placeholder="ssh-ed25519 AAAA…"
            value={key}
            onChange={setKey}
          />
        </div>
        <div className="actions">
          <span className="grow" role="alert" style={{ color: "var(--bad)" }}>
            {error}
          </span>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" tone="primary" disabled={!hosts.trim() || !key.trim()}>
            Trust it
          </Button>
        </div>
      </form>
    </Modal>
  );
}

function Hosts({ doc, title }: { doc: Doc; title: Title }) {
  const [adding, setAdding] = useState(false);
  return (
    <>
      {title(
        "Known hosts",
        "SSH host keys and server certificates you have trusted. Postern warns you when one of them changes.",
        <Button onClick={() => setAdding(true)}>
          <Plus size={14} />
          Trust an authority
        </Button>,
      )}
      {adding && <Authority onClose={() => setAdding(false)} />}
      {doc.knownHosts.length ? (
        <table className="table">
          <thead>
            <tr>
              <th>Server</th>
              <th>Kind</th>
              <th>Fingerprint</th>
              <th>Since</th>
              <th aria-label="Actions" />
            </tr>
          </thead>
          <tbody>
            {doc.knownHosts
              .toSorted((a, b) => a.host.localeCompare(b.host))
              .map((k) => (
                <tr key={k.id}>
                  <td className="selectable">
                    {k.host}
                    {k.port > 0 && `:${k.port}`}
                  </td>
                  <td className="muted">
                    {k.scheme === "ssh-ca" ? "SSH authority" : k.scheme.toUpperCase()} {k.algorithm}
                  </td>
                  <td className="mono faint selectable" style={{ overflowWrap: "anywhere" }}>
                    {k.fingerprint}
                  </td>
                  <td className="muted" style={{ whiteSpace: "nowrap" }}>
                    {when(k.addedAt)}
                  </td>
                  <td>
                    <IconButton
                      label={`Forget ${k.host}`}
                      small
                      onClick={() =>
                        remove(
                          "knownHosts",
                          { id: k.id, name: `the key of ${k.host}` },
                          "You are asked again on the next connection.",
                        )
                      }
                    >
                      <Trash2 size={14} />
                    </IconButton>
                  </td>
                </tr>
              ))}
          </tbody>
        </table>
      ) : (
        <p className="note">No servers yet. They are added on the first connection.</p>
      )}
    </>
  );
}

const OUTCOMES: Record<string, string> = {
  connected: "Open",
  closed: "Ended",
  failed: "Lost",
  // Another program shows it, and does not say when it ends.
  opened: "Handed over",
  // The app ended before the session did.
  unknown: "Ended with the app",
};

function History({ doc, title }: { doc: Doc; title: Title }) {
  const clear = async () => {
    if (
      (await ask({
        title: "Clear the history?",
        message: "The list of past connections is removed for good.",
        confirm: "Clear",
        danger: true,
      })) !== null
    )
      await attempt(() => call("history.clear"));
  };
  return (
    <>
      {title(
        "History",
        "The last 500 connections, in an encrypted file next to the vault.",
        <Button disabled={!doc.history.length} onClick={clear}>
          Clear
        </Button>,
      )}
      {doc.history.length ? (
        <table className="table">
          <thead>
            <tr>
              <th>Connection</th>
              <th>Address</th>
              <th>User</th>
              <th>Started</th>
              <th className="num">Lasted</th>
              <th>Result</th>
            </tr>
          </thead>
          <tbody>
            {doc.history.slice(0, 200).map((h) => {
              const node = doc.nodes.find((n) => n.id === h.nodeId);
              return (
                <tr key={h.id} className="pick" onDoubleClick={() => node && open(node)}>
                  <td>
                    <span className="row">
                      <Arch node={{ kind: "connection", protocol: h.protocol, color: node?.color ?? null }} />
                      {h.name}
                    </span>
                  </td>
                  <td className="mono muted">{h.target || PROTOCOLS[h.protocol].label}</td>
                  <td className="muted">{h.username}</td>
                  <td className="muted" style={{ whiteSpace: "nowrap" }}>
                    {when(h.startedAt)}
                  </td>
                  <td className="num muted">{h.endedAt ? duration(h.endedAt - h.startedAt) : ""}</td>
                  <td
                    className={h.outcome === "failed" ? "" : "muted"}
                    style={h.outcome === "failed" ? { color: "var(--bad)" } : undefined}
                  >
                    {OUTCOMES[h.outcome] ?? h.outcome}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      ) : (
        <p className="note">No connections yet.</p>
      )}
    </>
  );
}

// Import and export

function ImportExport({ doc, title }: { doc: Doc; title: Title }) {
  const [pending, setPending] = useState<{ token: string; preview: ImportPreview } | null>(null);
  const [parent, setParent] = useState("");
  const folders = doc.nodes
    .filter((n) => n.kind === "folder")
    .map((n) => ({ value: n.id, label: [...pathOf(doc.nodes, n), n.name].join(" / ") }));
  const read = async (path: string, password: string | null): Promise<void> => {
    try {
      setPending(await call("import.read", { path, password }));
    } catch (e) {
      const error = errorOf(e);
      if (error.message !== "password-required") return toast(error.message, "bad");
      const typed = await ask({
        title: "This file is protected",
        message: password ? "That password did not work." : "Enter the password it was saved with.",
        confirm: "Open",
        input: { label: "Password", value: "", secret: true },
      });
      if (typed) await read(path, typed);
    }
  };
  const start = async () => {
    const path = await pickFile("Choose a file to import");
    if (path) await read(path, null);
  };
  const apply = async () => {
    const count = await attempt(() => call<number>("import.apply", { token: pending?.token, parent: parent || null }));
    if (count === undefined) return;
    toast(`${count} connections imported.`, "ok");
    setPending(null);
  };
  const exportTo = async (secret: boolean) => {
    let password: string | null = null;
    if (secret) {
      password = await ask({
        title: "Protect the export",
        message: "Everything goes in, passwords and keys included. Choose a password of at least 10 characters.",
        confirm: "Continue",
        input: { label: "Password", value: "", secret: true },
      });
      if (password === null) return;
      if (password.length < 10) return toast("The password needs at least 10 characters.", "bad");
    }
    const path = await pickSave("Save the export as", secret ? "postern-export.json" : "postern-connections.json", [
      { name: "JSON", extensions: ["json"] },
    ]);
    if (path && (await attempt(async () => (await call("export.write", { path, password }), true))))
      toast("Exported.", "ok");
  };
  const p = pending?.preview;
  return (
    <>
      {title("Import and export", "Bring your connections along from the tool you use today.")}
      {!p && (
        <>
          <div className="stack">
            <div>
              <Button tone="primary" large onClick={start}>
                <ArrowDownToLine size={16} />
                Choose a file
              </Button>
            </div>
            <p className="muted">
              Reads mRemoteNG (confCons.xml, encrypted files too), Royal TS and TSX (.rtsz and JSON), Remote Desktop
              Manager (XML and JSON), PuTTY (.reg), OpenSSH config, .rdp files, CSV, and Postern's own exports. You see
              what is inside before anything is added.
            </p>
          </div>
          <div className="setting-group">
            <h2>Export</h2>
            <p className="muted">
              The encrypted export is a full copy for another computer. The plain one leaves out every password and key.
            </p>
            <div className="row">
              <Button onClick={() => exportTo(true)}>Encrypted export…</Button>
              <Button onClick={() => exportTo(false)}>Plain export without secrets…</Button>
            </div>
          </div>
        </>
      )}
      {p && (
        <div className="stack">
          <h2>
            {p.format}: {p.connections} connections in {p.folders} folders
          </h2>
          <p className="muted">
            {[
              ...p.protocols.map((x) => `${x.count} ${PROTOCOLS[x.protocol].label}`),
              p.credentials && `${p.credentials} credentials`,
              p.secrets && `${p.secrets} stored secrets`,
              p.snippets && `${p.snippets} snippets`,
            ]
              .filter(Boolean)
              .join(", ")}
          </p>
          {p.sample.length > 0 && (
            <div className="list">
              {p.sample.map((s, i) => (
                <div key={i} className="list-row" style={{ minHeight: 40 }}>
                  <Arch node={{ kind: "connection", protocol: s.protocol, color: null }} />
                  <span className="grow ellipsis">{s.name}</span>
                  <span className="faint mono">{s.host}</span>
                </div>
              ))}
            </div>
          )}
          {p.connections > p.sample.length && <p className="faint">And {p.connections - p.sample.length} more.</p>}
          {p.notes.map((n) => (
            <p key={n} className="note">
              {n}
            </p>
          ))}
          <SelectField
            label="Add to"
            value={parent}
            options={[{ value: "", label: "Top level" }, ...folders]}
            onChange={setParent}
          />
          <div className="row">
            <Button onClick={() => setPending(null)}>Cancel</Button>
            <Button tone="primary" disabled={!p.connections && !p.credentials && !p.snippets} onClick={apply}>
              Import
            </Button>
          </div>
        </div>
      )}
    </>
  );
}

// Settings

const set = (ui: Partial<UiSettings>) => void patchSettings({ ui });

function Appearance({ title }: { title: Title }) {
  const ui = useUi();
  return (
    <>
      {title("Appearance")}
      <div className="field">
        <span className="label">Theme</span>
        <div>
          <Segmented
            label="Theme"
            value={ui.theme}
            onChange={(theme) => set({ theme })}
            options={[
              { value: "system", label: "Like the system" },
              { value: "dark", label: "Dark" },
              { value: "light", label: "Light" },
            ]}
          />
        </div>
      </div>
      <div className="field">
        <span className="label">Terminal colours</span>
        <div className="swatches">
          {Object.entries(SCHEMES).map(([name, t]) => (
            <button
              key={name}
              type="button"
              className="swatch"
              aria-pressed={ui.scheme === name}
              onClick={() => set({ scheme: name })}
            >
              <pre style={{ background: t.background, color: t.foreground }}>
                <span style={{ color: t.green }}>ops@web</span>:<span style={{ color: t.blue }}>~</span>$ ls{"\n"}
                <span style={{ color: t.blue }}>etc</span> <span style={{ color: t.red }}>core</span>{" "}
                <span style={{ color: t.yellow }}>log</span> <span style={{ color: t.cyan }}>run</span>
              </pre>
              <div className="label">{name}</div>
            </button>
          ))}
        </div>
      </div>
      <div className="grid-2">
        <TextField
          label="Terminal font"
          placeholder="JetBrains Mono"
          value={ui.fontFamily}
          onChange={(fontFamily) => set({ fontFamily: fontFamily.replace(/["';{}]/g, "") })}
          hint="Any monospaced font installed on this computer."
        />
        <NumberField
          label="Font size"
          min={6}
          max={48}
          value={ui.fontSize}
          onChange={(v) => set({ fontSize: v ?? 13 })}
        />
      </div>
      <SelectField
        label="Cursor"
        value={ui.cursor}
        options={[
          { value: "block", label: "Block" },
          { value: "bar", label: "Bar" },
          { value: "underline", label: "Underline" },
        ]}
        onChange={(v) => set({ cursor: v as UiSettings["cursor"] })}
      />
      <p className="note" style={{ fontFamily: fontStack(ui.fontFamily), fontSize: ui.fontSize }}>
        0O 1lI {"{}[]()"} =&gt; != the quick brown fox
      </p>
    </>
  );
}

function Sessions({ settings, title }: { settings: SettingsType; title: Title }) {
  const ui = useUi();
  const temporary = useStore((s) => !!s.status?.temporary);
  const { logDir } = settings;
  return (
    <>
      {title("Sessions")}
      <Switch
        label="Reconnect when the network drops"
        hint="Up to five times, with growing pauses. A refused login is never repeated."
        checked={ui.autoReconnect}
        onChange={(autoReconnect) => set({ autoReconnect })}
      />
      <Switch
        label="Ask before closing a live session"
        checked={ui.confirmClose}
        onChange={(confirmClose) => set({ confirmClose })}
      />
      <Switch
        label="Copy as soon as text is selected"
        checked={ui.copyOnSelect}
        onChange={(copyOnSelect) => set({ copyOnSelect })}
      />
      <Switch
        label="Warn before pasting several lines"
        checked={ui.pasteWarning}
        onChange={(pasteWarning) => set({ pasteWarning })}
      />
      <SelectField
        label="When sudo asks for the password"
        value={ui.sudo}
        onChange={(v) => set({ sudo: v as UiSettings["sudo"] })}
        options={[
          { value: "offer", label: "Offer to type it" },
          { value: "type", label: "Type it right away" },
          { value: "off", label: "Do nothing" },
        ]}
        hint={
          ui.sudo === "type"
            ? "Convenient, but a server can print the same question to get the password without asking you. Choose this only if you trust all of them."
            : `Uses the password you signed in with. ${keyHint("P")} types it.`
        }
      />
      <Switch
        label="Show which hosts answer"
        hint="Tries the port of every connection once a minute. Busy networks may see that as a port scan."
        checked={ui.probeHosts}
        onChange={(probeHosts) => {
          set({ probeHosts });
          if (!probeHosts) setStore({ reach: {} });
        }}
      />
      <Switch
        label="Use Cmd as Ctrl in remote desktops"
        hint="So that Cmd+C copies in Windows. Matters on a Mac only."
        checked={ui.commandAsControl}
        onChange={(commandAsControl) => set({ commandAsControl })}
      />
      <NumberField
        label="Lines to keep per terminal"
        min={100}
        max={200000}
        value={ui.scrollback}
        onChange={(v) => set({ scrollback: v ?? 10000 })}
      />
      {!temporary && (
        <Switch
          label="Open the tabs from last time"
          hint="Right after unlocking. Otherwise the start page offers them."
          checked={ui.restoreTabs}
          onChange={(restoreTabs) => set({ restoreTabs })}
        />
      )}
      <TextField
        label="Your own editor (optional)"
        mono
        placeholder="The usual one for each kind of file"
        value={settings.editor}
        onChange={(editor) => void patchSettings({ editor })}
        hint="The program that opens files of a server with “Edit in my own editor”. What you save there is uploaded."
      />
      <div className="setting-group">
        <h2>Recordings</h2>
        <p className="muted">
          Recording is switched on per connection, or in the bar below a terminal. You find and play them under
          Recordings.
        </p>
        <Switch
          label="Keep them as plain text"
          hint="Other programs can read the files then, and so can everyone else who gets hold of them. Otherwise only your vault opens them. Affects new recordings."
          checked={settings.logsReadable}
          onChange={(logsReadable) => void patchSettings({ logsReadable })}
        />
        <div className="with-button">
          <input
            className="input mono"
            readOnly
            aria-label="Folder for recordings"
            value={logDir ?? "Next to the settings"}
          />
          <Button
            onClick={async () => {
              const path = await pickFolder("Keep recordings in");
              if (path) await patchSettings({ logDir: path });
            }}
          >
            Choose…
          </Button>
          {logDir && <Button onClick={() => patchSettings({ logDir: null })}>Reset</Button>}
        </div>
      </div>
    </>
  );
}

function Security({ settings, title }: { settings: SettingsType; title: Title }) {
  const status = useStore((s) => s.status);
  const [form, setForm] = useState<{ current: string; next: string; repeat: string } | null>(null);
  const change = async () => {
    if (!form) return;
    if (form.next !== form.repeat) return toast("The two new passwords differ.", "bad");
    if (
      await attempt(async () => (await call("vault.changePassword", { current: form.current, new: form.next }), true))
    ) {
      toast("The master password was changed.", "ok");
      setForm(null);
    }
  };
  return (
    <>
      {title("Security")}
      {status?.temporary ? (
        <p className="note">
          Without a vault there is no password, so Postern does not lock. Lock your computer when you leave it.
        </p>
      ) : (
        <SelectField
          label="Lock after"
          value={String(settings.autoLockMinutes)}
          onChange={(v) => patchSettings({ autoLockMinutes: Number(v) })}
          hint="Counts from your last key press or click. Sessions keep running behind the lock."
          options={[
            [1, "1 minute"],
            [5, "5 minutes"],
            [15, "15 minutes"],
            [30, "30 minutes"],
            [60, "1 hour"],
            [240, "4 hours"],
            [0, "Never"],
          ].map(([v, label]) => ({ value: String(v), label: String(label) }))}
        />
      )}
      {!status?.temporary && (
        <Switch
          label="Lock together with the computer"
          hint="As soon as the screen is locked or the computer goes to sleep."
          checked={settings.lockWithComputer}
          onChange={(lockWithComputer) => void patchSettings({ lockWithComputer })}
        />
      )}
      <SelectField
        label="Clear copied passwords after"
        value={String(settings.clipboardClearSeconds)}
        onChange={(v) => patchSettings({ clipboardClearSeconds: Number(v) })}
        options={[
          [10, "10 seconds"],
          [30, "30 seconds"],
          [60, "1 minute"],
          [180, "3 minutes"],
          [0, "Never"],
        ].map(([v, label]) => ({ value: String(v), label: String(label) }))}
      />
      {!status?.temporary && <QuickUnlock />}
      {!status?.temporary && (
        <div className="setting-group">
          <h2>Master password</h2>
          {form ? (
            <form
              className="stack"
              onSubmit={(e) => {
                e.preventDefault();
                void change();
              }}
            >
              <TextField
                label="Current password"
                type="password"
                autoFocus
                value={form.current}
                onChange={(current) => setForm({ ...form, current })}
              />
              <TextField
                label="New password"
                type="password"
                value={form.next}
                onChange={(next) => setForm({ ...form, next })}
                hint={form.next ? strength(form.next).text : undefined}
              />
              <TextField
                label="Repeat the new password"
                type="password"
                value={form.repeat}
                onChange={(repeat) => setForm({ ...form, repeat })}
              />
              <p className="note">Older backups still open with the old password.</p>
              <div className="row">
                <Button onClick={() => setForm(null)}>Cancel</Button>
                <Button type="submit" tone="primary" disabled={form.next.length < 10}>
                  Change it
                </Button>
              </div>
            </form>
          ) : (
            <div>
              <Button onClick={() => setForm({ current: "", next: "", repeat: "" })}>
                Change the master password…
              </Button>
            </div>
          )}
        </div>
      )}
    </>
  );
}

const UNLOCK_HINTS = {
  off: "Nothing is kept on this computer.",
  device:
    "The key is in the system keychain, and nobody is asked. Whoever can use your account on this computer can open the vault.",
};

function QuickUnlock() {
  const status = useStore((s) => s.status);
  const [busy, setBusy] = useState(false);
  if (!status) return null;
  const { biometry } = status;
  const value = status.biometricUnlock ? "biometric" : status.deviceUnlock ? "device" : "off";
  const change = async (how: string) => {
    setBusy(true);
    await attempt(() => call("vault.quickUnlock", { how }));
    await reloadStatus();
    setBusy(false);
  };
  return (
    <SelectField
      label="Open the vault with"
      value={value}
      onChange={(how) => !busy && void change(how)}
      options={[
        { value: "off", label: "The master password only" },
        ...(biometry ? [{ value: "biometric", label: biometry }] : []),
        { value: "device", label: "This computer, without asking" },
      ]}
      hint={
        value === "biometric"
          ? `The key is locked by this computer's security chip and opens after ${biometry} only. The master password always works too, and you need it once after ${biometry === "Touch ID" ? "fingerprints are added or removed" : "Windows Hello is set up again"}.`
          : UNLOCK_HINTS[value]
      }
    />
  );
}

function VaultFile({ title }: { title: Title }) {
  const [info, setInfo] = useState<{ path: string; backups: string } | null>(null);
  useEffect(
    () =>
      void call("vault.info")
        .then(setInfo)
        .catch(() => {}),
    [],
  );
  const path = (label: string, value?: string) => (
    <div className="field">
      <span className="label">{label}</span>
      <div className="with-button">
        <input className="input mono" readOnly aria-label={label} value={value ?? ""} />
        <IconButton label={`Copy the path of ${label.toLowerCase()}`} onClick={() => value && copyText(value)}>
          <Copy size={15} />
        </IconButton>
      </div>
    </div>
  );
  return (
    <>
      {title("Vault file")}
      {path("Vault", info?.path)}
      {path("Folder of the backups", info?.backups)}
      <p className="note">
        You can keep the vault in a synced folder and open it on several computers. Changes from the other side are
        picked up on their own, and the file is encrypted before it leaves the app.
      </p>
      <Backups />
    </>
  );
}

/** The changelog of a version, which uses only headings and lists. */
const Notes = ({ text }: { text: string }) => (
  <div className="notes selectable">
    {text
      .replaceAll("**", "")
      .split("\n")
      .filter((line) => line.trim())
      .map((line) => {
        const [, mark, rest] = /^(#+|-) +(.*)$/.exec(line) ?? [null, "", line];
        return mark === "-" ? <li key={line}>{rest}</li> : mark ? <h3 key={line}>{rest}</h3> : <p key={line}>{rest}</p>;
      })}
  </div>
);

function Updates({ title }: { title: Title }) {
  const ui = useUi();
  const version = useStore((s) => s.status?.version);
  const { found, phase, progress } = useUpdate();
  return (
    <>
      {title("Updates")}
      <p>
        You have version {version}.{phase === "current" && " It is the latest one."}
      </p>
      {found && (
        <div className="stack">
          <h2>Version {found.version} is ready</h2>
          {found.body && <Notes text={found.body} />}
          {phase === "loading" && (
            <div className="meter" role="progressbar" aria-label="Download" aria-valuenow={Math.round(progress * 100)}>
              <div style={{ width: `${progress * 100}%` }} />
            </div>
          )}
          <div>
            {phase === "ready" ? (
              <Button tone="primary" onClick={() => attempt(restart)}>
                Restart now
              </Button>
            ) : (
              <Button tone="primary" disabled={phase === "loading"} onClick={installUpdate}>
                {phase === "loading" ? "Installing" : "Download and install"}
              </Button>
            )}
          </div>
          <p className="muted">Restarting ends your open sessions.</p>
        </div>
      )}
      {!found && (
        <div>
          <Button disabled={!inApp || phase === "checking"} onClick={() => checkForUpdate(false)}>
            {phase === "checking" ? "Looking" : "Look for updates"}
          </Button>
        </div>
      )}
      <Switch
        label="Look for updates at start"
        hint="Asks GitHub for the latest release. Nothing about you or your vault is sent."
        checked={ui.checkUpdates}
        onChange={(checkUpdates) => set({ checkUpdates })}
      />
      <div className="setting-group">
        <h2>About</h2>
        <p className="muted">
          Postern is open source under the MIT licence. Updates are signed, and one with a wrong signature is refused.
        </p>
        <div className="row">
          <Button onClick={() => openLink("https://eliasthecactus.github.io/postern/")}>Documentation</Button>
          <Button onClick={() => openLink("https://github.com/eliasthecactus/postern")}>Source code</Button>
          <Button onClick={() => openLink("https://github.com/eliasthecactus/postern/issues")}>Report a problem</Button>
        </div>
      </div>
    </>
  );
}
