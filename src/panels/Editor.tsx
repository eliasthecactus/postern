import { FileKey, Plus, Search, Trash2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { call, errorOf } from "../lib/bridge";
import { when } from "../lib/format";
import {
  COLORS,
  describeAuth,
  describeVia,
  emptyLogin,
  inheritedFrom,
  newNode,
  PLATFORMS,
  PROTOCOLS,
  PROVIDERS,
} from "../lib/model";
import { pickFile } from "../lib/platform";
import { isShareRoot, mayEdit, nameOf, shareAt } from "../lib/shares";
import {
  attempt,
  edit,
  onTop,
  open,
  platformOf,
  refreshPlatform,
  reveal,
  saveItem,
  setStore,
  useStore,
} from "../lib/store";
import { SCHEMES } from "../lib/themes";
import { descendants, orderAt, pathOf } from "../lib/tree";
import type { Auth, Doc, Forward, Login, Node, PamRef, Platform, Protocol, SecretSummary, Via } from "../lib/types";
import {
  Button,
  IconButton,
  Modal,
  NumberField,
  ProtocolIcon,
  SecretField,
  Segmented,
  SelectField,
  Switch,
  TextArea,
  TextField,
} from "../ui/kit";

type Change<T> = (patch: Partial<T>) => void;
type Section = "general" | "platform" | "login" | "route" | "options" | "tunnels" | "notes";

export function Editor() {
  const editing = useStore((s) => s.editing);
  const doc = useStore((s) => s.doc);
  if (!editing || !doc) return null;
  return <NodeEditor key={editing.id || "new"} initial={editing} doc={doc} />;
}

function NodeEditor({ initial, doc }: { initial: Node; doc: Doc }) {
  // Older vaults may lack fields that were added later.
  const [base] = useState<Node>(() => ({ ...newNode(initial.kind, initial.parent, initial.protocol), ...initial }));
  const [node, setNode] = useState(base);
  const [section, setSection] = useState<Section>("general");
  const [error, setError] = useState("");
  const change: Change<Node> = (patch) => setNode((n) => ({ ...n, ...patch }));
  const folder = node.kind === "folder";
  const { protocol } = node;
  // Machines of a shared platform are everyone's own list.
  const share = isShareRoot(node) ? node.share : node.remote ? null : shareAt(doc, node.parent);
  const locked = !!initial.id && !mayEdit(doc, initial.share);
  const part = { node, change, doc, share, locked };
  const network = PROTOCOLS[protocol].host && protocol !== "app";
  const signsIn = !["serial", "local"].includes(protocol);
  const sections: { value: Section; label: string }[] = [
    { value: "general", label: "General" },
    ...(node.platform ? [{ value: "platform" as const, label: "Sign-in" }] : []),
    ...(folder || signsIn
      ? [{ value: "login" as const, label: node.platform ? "Login for the machines" : "Login" }]
      : []),
    ...(folder || network ? [{ value: "route" as const, label: "Route" }] : []),
    ...(!folder && !["web", "app", "serial", "guacamole", "proxmox"].includes(protocol)
      ? [{ value: "options" as const, label: "Options" }]
      : []),
    ...(!folder && protocol === "ssh" ? [{ value: "tunnels" as const, label: "Tunnels" }] : []),
    { value: "notes", label: "Notes" },
  ];
  const current = sections.some((s) => s.value === section) ? section : "general";

  const save = async (connect: boolean) => {
    const name =
      node.name.trim() ||
      node.host.trim() ||
      node.web.url.replace(/^https?:\/\//, "") ||
      node.serial.device ||
      node.app.program ||
      (folder ? "" : PROTOCOLS[protocol].label);
    if (!name) return setError("Give this folder a name.");
    if (node.platform && !node.platform.url.trim())
      return setError(`Enter the address of ${PLATFORMS[node.platform.kind].label}.`);
    const order =
      node.id && node.parent === initial.parent
        ? node.order
        : orderAt(doc.nodes, node.parent, null, true, new Set([node.id]));
    try {
      const item = onTop("nodes", { ...node, name, host: node.host.trim(), order }, base);
      const id = await saveItem("nodes", item);
      edit(null);
      setStore({ selection: [id] });
      reveal(item.parent);
      if (connect) open({ ...item, id });
      if (node.platform && JSON.stringify(node.platform) !== JSON.stringify(initial.id && initial.platform))
        void refreshPlatform(id);
    } catch (e) {
      setError(errorOf(e).message);
    }
  };

  return (
    <Modal
      label={node.id ? `Edit ${initial.name}` : folder ? "New folder" : "New connection"}
      onClose={() => edit(null)}
    >
      <form
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          void save(false);
        }}
      >
        <div className="head">
          <input
            className="input grow"
            aria-label="Name"
            autoFocus
            placeholder={folder ? "Folder name" : "Name"}
            value={node.name}
            spellCheck={false}
            disabled={locked}
            onChange={(e) => change({ name: e.target.value })}
          />
        </div>
        <div className="sections">
          <Segmented label="Section" value={current} options={sections} onChange={setSection} />
        </div>
        <div className="content">
          {locked && (
            <p className="note">
              You may use what is in {nameOf(doc, initial.share)}, but not change it. A login of your own is up to you.
            </p>
          )}
          {current === "general" && (
            <fieldset disabled={locked}>
              <General {...part} />
              {share && share !== initial.share && (
                <p className="note">
                  Everyone in {nameOf(doc, share)} will have this {folder ? "folder" : "connection"}, with the login
                  that is saved in it.
                </p>
              )}
              {initial.id && initial.share && <About share={initial.share} item={initial.id} />}
            </fieldset>
          )}
          {current === "platform" && node.platform && (
            <PlatformSignIn
              {...part}
              platform={node.platform}
              change={(patch) => change({ platform: { ...node.platform!, ...patch } })}
            />
          )}
          {current === "login" && <Access {...part} />}
          {current === "route" && (
            <fieldset disabled={locked}>
              <Route {...part} />
            </fieldset>
          )}
          {current === "options" && (
            <fieldset disabled={locked}>
              <Options {...part} />
            </fieldset>
          )}
          {current === "tunnels" && (
            <fieldset disabled={locked}>
              <Tunnels
                forwards={node.ssh.forwards}
                onChange={(forwards) => change({ ssh: { ...node.ssh, forwards } })}
              />
            </fieldset>
          )}
          {current === "notes" && (
            <fieldset disabled={locked}>
              <TextArea label="Notes" rows={12} value={node.notes} onChange={(notes) => change({ notes })} />
              {!folder && (
                <TextField
                  label="Tags"
                  hint="Separated by commas. The filter finds them."
                  value={node.tags.join(", ")}
                  onChange={(text) => change({ tags: text.split(",").map((t) => t.trimStart()) })}
                />
              )}
            </fieldset>
          )}
        </div>
        <div className="actions">
          <span className="grow" role="alert" style={{ color: "var(--bad)" }}>
            {error}
          </span>
          <Button onClick={() => edit(null)}>Cancel</Button>
          {!folder && <Button onClick={() => save(true)}>Save and connect</Button>}
          <Button type="submit" tone="primary">
            Save
          </Button>
        </div>
      </form>
    </Modal>
  );
}

type PartProps = {
  node: Node;
  change: Change<Node>;
  doc: Doc;
  /** The shared vault that the entry belongs to. */
  share: string | null;
  /** We may use the entry, but not change it. */
  locked: boolean;
};

/** What an entry of a shared vault may refer to: only things that everyone in it has. */
const within =
  (share: string | null) =>
  (item: { share: string | null }): boolean =>
    !share || item.share === share;

function About({ share, item }: { share: string; item: string }) {
  const [last, setLast] = useState<{ by: string | null; at: number } | null>(null);
  useEffect(() => {
    void call("share.about", { id: share, item })
      .then(setLast)
      .catch(() => {});
  }, [share, item]);
  return last?.by ? (
    <p className="hint">
      Last changed by {last.by}, {when(last.at)}
    </p>
  ) : null;
}

function General({ node, change, doc }: PartProps) {
  const [ports, setPorts] = useState<{ device: string; label: string }[]>([]);
  const { protocol } = node;
  useEffect(() => {
    if (protocol === "serial")
      void call("serial.ports")
        .then(setPorts)
        .catch(() => {});
  }, [protocol]);
  const blocked = useMemo(
    () => new Set(node.id ? [node.id, ...descendants(doc.nodes, node.id).map((n) => n.id)] : []),
    [doc, node.id],
  );
  const folders = doc.nodes
    .filter((n) => n.kind === "folder" && !blocked.has(n.id) && (mayEdit(doc, n.share) || n.id === node.parent))
    .map((n) => ({ value: n.id, label: [...pathOf(doc.nodes, n), n.name].join(" / ") }))
    .sort((a, b) => a.label.localeCompare(b.label));
  const info = PROTOCOLS[protocol];
  // Consoles exist only for what a platform reported.
  const offered = (Object.keys(PROTOCOLS) as Protocol[]).filter(
    (p) => p !== "guacamole" && (p !== "proxmox" || platformOf(node)?.kind === "proxmox"),
  );
  return (
    <>
      {node.platform && (
        <>
          <TextField
            label={`Address of ${PLATFORMS[node.platform.kind].label}`}
            mono
            placeholder={PLATFORMS[node.platform.kind].urlHint}
            value={node.platform.url}
            hint={PLATFORMS[node.platform.kind].what}
            onChange={(url) => change({ platform: { ...node.platform!, url } })}
          />
          <Switch
            label="Keep it up to date"
            hint="Looks for changes after unlocking and every five minutes, as long as that needs no questions."
            checked={node.platform.autoRefresh}
            onChange={(autoRefresh) => change({ platform: { ...node.platform!, autoRefresh } })}
          />
        </>
      )}
      {node.kind === "connection" && protocol === "guacamole" && (
        <p className="note">Guacamole decides where this connection goes and signs in to it.</p>
      )}
      {node.kind === "connection" && protocol !== "guacamole" && (
        <>
          <div className="protocols" role="group" aria-label="Type">
            {offered.map((p) => (
              <button key={p} type="button" aria-pressed={p === protocol} onClick={() => change({ protocol: p })}>
                <ProtocolIcon protocol={p} size={15} />
                {PROTOCOLS[p].label}
              </button>
            ))}
          </div>
          {info.host && protocol !== "app" && (
            <div className="grid-host">
              <TextField
                label="Host"
                mono
                placeholder={node.remote ? "Looked up when you connect" : "server.example.com"}
                value={node.host}
                onChange={(host) => change({ host })}
              />
              <NumberField
                label="Port"
                placeholder={String(info.port)}
                min={1}
                value={node.port}
                onChange={(port) => change({ port })}
              />
            </div>
          )}
          {protocol === "web" && (
            <>
              <TextField
                label="Address"
                mono
                placeholder="https://router.example.com"
                value={node.web.url}
                onChange={(url) => change({ web: { ...node.web, url } })}
              />
              <Switch
                label="Open in the default browser"
                hint="Otherwise a private window opens. It forgets its cookies when it closes."
                checked={node.web.systemBrowser}
                onChange={(systemBrowser) => change({ web: { ...node.web, systemBrowser } })}
              />
            </>
          )}
          {protocol === "serial" && <SerialFields node={node} change={change} ports={ports} />}
          {protocol === "local" && (
            <>
              <TextField
                label="Shell"
                mono
                placeholder="Your default shell"
                value={node.local.shell}
                onChange={(shell) => change({ local: { ...node.local, shell } })}
              />
              <TextArea
                label="Arguments"
                hint="One per line."
                mono
                rows={2}
                value={node.local.args.join("\n")}
                onChange={(text) => change({ local: { ...node.local, args: text ? text.split("\n") : [] } })}
              />
              <TextField
                label="Start in"
                mono
                placeholder="Your home folder"
                value={node.local.cwd}
                onChange={(cwd) => change({ local: { ...node.local, cwd } })}
              />
            </>
          )}
          {protocol === "app" && (
            <>
              <TextField
                label="Program"
                mono
                placeholder="/usr/bin/psql"
                value={node.app.program}
                onChange={(program) => change({ app: { ...node.app, program } })}
              />
              <TextArea
                label="Arguments"
                mono
                rows={3}
                hint="One per line. {host}, {port}, {username}, {domain} and {name} are filled in. Passwords are left out on purpose: other users of this computer can read command lines."
                value={node.app.args.join("\n")}
                onChange={(text) => change({ app: { ...node.app, args: text ? text.split("\n") : [] } })}
              />
              <div className="grid-host">
                <TextField label="Host" mono value={node.host} onChange={(host) => change({ host })} />
                <NumberField label="Port" value={node.port} onChange={(port) => change({ port })} />
              </div>
            </>
          )}
        </>
      )}
      <SelectField
        label="Folder"
        value={node.parent ?? ""}
        options={[{ value: "", label: "Top level" }, ...folders]}
        onChange={(parent) => change({ parent: parent || null })}
      />
      <div className="field">
        <span className="label">Colour</span>
        <div className="colors">
          <button
            type="button"
            aria-label="No colour"
            aria-pressed={!node.color}
            onClick={() => change({ color: null })}
          />
          {COLORS.map((c) => (
            <button
              key={c}
              type="button"
              aria-label={c}
              aria-pressed={node.color === c}
              style={{ "--tint": c } as React.CSSProperties}
              onClick={() => change({ color: c })}
            />
          ))}
        </div>
      </div>
      {node.kind === "connection" && info.host && protocol !== "app" && (
        <TextField
          label="MAC address for Wake-on-LAN (optional)"
          mono
          placeholder="00:11:22:33:44:55"
          value={node.mac}
          onChange={(mac) => change({ mac })}
        />
      )}
    </>
  );
}

function SerialFields({
  node,
  change,
  ports,
}: {
  node: Node;
  change: Change<Node>;
  ports: { device: string; label: string }[];
}) {
  const { serial } = node;
  const set = (patch: Partial<Node["serial"]>) => change({ serial: { ...serial, ...patch } });
  const list = (values: (string | number)[]) => values.map((v) => ({ value: String(v), label: String(v) }));
  return (
    <>
      <TextField
        label="Port"
        mono
        list="serial-ports"
        placeholder="/dev/cu.usbserial or COM3"
        value={serial.device}
        onChange={(device) => set({ device })}
        hint={ports.length ? undefined : "No serial port is plugged in right now."}
      />
      <datalist id="serial-ports">
        {ports.map((p) => (
          <option key={p.device} value={p.device}>
            {p.label}
          </option>
        ))}
      </datalist>
      <div className="grid-2">
        <SelectField
          label="Speed"
          value={String(serial.baud)}
          options={list([1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600])}
          onChange={(v) => set({ baud: Number(v) })}
        />
        <SelectField
          label="Data bits"
          value={String(serial.dataBits)}
          options={list([5, 6, 7, 8])}
          onChange={(v) => set({ dataBits: Number(v) })}
        />
        <SelectField
          label="Parity"
          value={serial.parity}
          options={[
            { value: "none", label: "None" },
            { value: "odd", label: "Odd" },
            { value: "even", label: "Even" },
          ]}
          onChange={(parity) => set({ parity })}
        />
        <SelectField
          label="Stop bits"
          value={String(serial.stopBits)}
          options={list([1, 2])}
          onChange={(v) => set({ stopBits: Number(v) })}
        />
        <SelectField
          label="Flow control"
          value={serial.flow}
          options={[
            { value: "none", label: "None" },
            { value: "software", label: "XON/XOFF" },
            { value: "hardware", label: "RTS/CTS" },
          ]}
          onChange={(flow) => set({ flow })}
        />
      </div>
    </>
  );
}

// Login

export function LoginFields({
  login,
  change,
  protocol,
  token,
  codes,
  reveal,
}: {
  login: Login;
  change: Change<Login>;
  protocol?: Protocol;
  /** The login is an API token. */
  token?: boolean;
  /** One-time codes make sense without the other SSH options. */
  codes?: boolean;
  reveal?: (path: string) => Promise<string | undefined>;
}) {
  const keys = !protocol || protocol === "ssh" || protocol === "sftp";
  const domain = !protocol || protocol === "rdp";
  const [advanced, setAdvanced] = useState(
    login.privateKey.$secret === true || login.totp.$secret === true || login.useAgent,
  );
  const loadKey = async () => {
    const path = await pickFile("Choose a private key");
    if (path) await attempt(async () => change({ privateKey: { $secret: await call<string>("key.read", { path }) } }));
  };
  return (
    <>
      <div className={domain ? "grid-2" : ""}>
        <TextField
          label={token ? "Token ID" : "User name"}
          value={login.username}
          onChange={(username) => change({ username })}
        />
        {domain && (
          <TextField label="Domain (optional)" value={login.domain} onChange={(value) => change({ domain: value })} />
        )}
      </div>
      <SecretField
        label={token ? "Secret of the token" : "Password"}
        value={login.password}
        onChange={(password) => change({ password })}
        onReveal={reveal && (() => reveal("password"))}
      />
      {codes && !token && (
        <SecretField
          label="One-time code seed (TOTP, optional)"
          hint="Without it you are asked for the code. Keeping it next to the password means one vault holds both factors."
          value={login.totp}
          onChange={(totp) => change({ totp })}
        />
      )}
      {keys && !advanced && (
        <div>
          <Button tone="quiet" onClick={() => setAdvanced(true)}>
            <FileKey size={14} />
            SSH key, agent or one-time codes
          </Button>
        </div>
      )}
      {keys && advanced && (
        <>
          <SecretField
            label="Private key"
            area
            placeholder="Paste an OpenSSH, PEM or PuTTY key"
            value={login.privateKey}
            onChange={(privateKey) => change({ privateKey })}
            hint={
              <button type="button" className="link" onClick={loadKey}>
                Read it from a file
              </button>
            }
          />
          <SecretField
            label="Passphrase of the key"
            value={login.passphrase}
            onChange={(passphrase) => change({ passphrase })}
          />
          <Switch
            label="Offer the keys of the SSH agent"
            checked={login.useAgent}
            onChange={(useAgent) => change({ useAgent })}
          />
          <SecretField
            label="One-time code seed (TOTP)"
            hint="Answers verification code prompts. Keeping it next to the password means one vault holds both factors."
            value={login.totp}
            onChange={(totp) => change({ totp })}
          />
        </>
      )}
    </>
  );
}

function PlatformSignIn({
  node,
  platform,
  change,
  ...rest
}: Omit<PartProps, "change"> & { platform: Platform; change: Change<Platform> }) {
  const { label } = PLATFORMS[platform.kind];
  return (
    <>
      <p className="note">
        For {label} itself. The machines get the login of the next page, so this one never goes to them.
      </p>
      <Access
        node={{ ...node, auth: platform.auth, ownAuth: platform.ownAuth }}
        change={({ auth, ownAuth }) => change({ ...(auth && { auth }), ...(ownAuth !== undefined && { ownAuth }) })}
        platform={platform}
        {...rest}
      />
      <fieldset disabled={rest.locked}>
        {platform.kind === "proxmox" && (
          <Switch
            label="This is an API token"
            hint="The user name is then the token ID, such as root@pam!postern, and the password its secret. The console of a node itself needs a real login."
            checked={platform.apiToken}
            onChange={(apiToken) => change({ apiToken })}
          />
        )}
        <Switch
          label="Allow http"
          hint="Anyone on the way can then read the password. Without this only https is used, except on this computer."
          checked={platform.insecure}
          onChange={(insecure) => change({ insecure })}
        />
      </fieldset>
    </>
  );
}

type AccessProps = PartProps & { platform?: Platform };

/** In a shared vault everyone gets the same login, or uses one that only they know. */
function Access(props: AccessProps) {
  const { node, change, doc, share, locked } = props;
  if (!share) return <LoginChoice {...props} path="auth" />;
  const own = node.ownAuth;
  return (
    <>
      <Segmented
        label="Which login"
        value={own ? "own" : "all"}
        options={[
          { value: "all", label: "The same for everyone" },
          { value: "own", label: "Only mine" },
        ]}
        onChange={(value) => change({ ownAuth: value === "own" ? { mode: "inline", ...emptyLogin() } : null })}
      />
      {own ? (
        <>
          <p className="hint">
            It stays in your vault, and the others do not see it. If someone changes where it goes, Postern asks you
            first.
          </p>
          <LoginChoice
            {...props}
            node={{ ...node, auth: own }}
            change={(patch) => patch.auth && change({ ownAuth: patch.auth })}
            share={null}
            path="ownAuth"
          />
        </>
      ) : locked ? (
        <p className="note">{describeAuth(doc, node.auth)}</p>
      ) : (
        <>
          <LoginChoice {...props} path="auth" />
          {node.auth.mode === "inline" && (
            <p className="note">Everyone in {nameOf(doc, share)} can sign in with this, and could read the password.</p>
          )}
        </>
      )}
    </>
  );
}

function LoginChoice({ node, change, doc, share, platform, path: field }: AccessProps & { path: "auth" | "ownAuth" }) {
  const credentials = doc.credentials.filter(within(share));
  const { auth } = node;
  const source = inheritedFrom(doc, node, "auth");
  const set = (next: Auth) => change({ auth: next });
  const modes = [
    { value: "inherit", label: source ? `Same as ${source.name}` : "Same as the folder" },
    { value: "saved", label: "Saved credential" },
    { value: "pam", label: "From a PAM system or password manager" },
    { value: "inline", label: "Only for this entry" },
    { value: "prompt", label: "Ask every time" },
    { value: "none", label: "No login" },
  ].filter(({ value }) => !platform || !["inherit", "none"].includes(value)) as {
    value: Auth["mode"];
    label: string;
  }[];
  const pick = (mode: string) => {
    if (mode === auth.mode) return;
    const username = "username" in auth ? auth.username : "";
    switch (mode as Auth["mode"]) {
      case "inline":
        return set({ mode: "inline", ...emptyLogin(), username });
      case "prompt":
        return set({ mode: "prompt", username });
      case "saved":
        return set({ mode: "saved", credentialId: credentials[0]?.id ?? "" });
      case "pam":
        return set({
          mode: "pam",
          providerId: doc.providers.find(within(share))?.id ?? "",
          secretId: "",
          label: "",
          username: "",
          domain: "",
          proxy: false,
        });
      default:
        return set({ mode: mode as "inherit" | "none" });
    }
  };
  return (
    <>
      <SelectField
        label="Login"
        value={auth.mode}
        options={modes}
        onChange={pick}
        hint={
          auth.mode === "inherit"
            ? source
              ? describeAuth(doc, source.ownAuth ?? source.auth)
              : "No folder above sets a login, so you are asked when one is needed."
            : undefined
        }
      />
      {auth.mode === "prompt" && (
        <TextField
          label="User name to suggest (optional)"
          value={auth.username}
          onChange={(username) => set({ mode: "prompt", username })}
        />
      )}
      {auth.mode === "inline" && (
        <LoginFields
          login={auth}
          protocol={platform ? "web" : node.kind === "folder" ? undefined : node.protocol}
          token={platform?.apiToken}
          codes={!!platform}
          change={(patch) => set({ ...auth, ...patch })}
          reveal={
            node.id
              ? (path) =>
                  attempt(() =>
                    call("secret.reveal", {
                      collection: "nodes",
                      id: node.id,
                      path: `${platform ? "platform." : ""}${field}.${path}`,
                    }),
                  )
              : undefined
          }
        />
      )}
      {auth.mode === "saved" &&
        (credentials.length ? (
          <SelectField
            label="Credential"
            value={auth.credentialId}
            options={[
              ...(credentials.some((c) => c.id === auth.credentialId)
                ? []
                : [{ value: auth.credentialId, label: "Choose one" }]),
              ...credentials.map((c) => ({ value: c.id, label: c.name })),
            ]}
            onChange={(credentialId) => set({ mode: "saved", credentialId })}
          />
        ) : (
          <p className="note">
            {share
              ? `There are no credentials in ${nameOf(doc, share)} yet. Under Credentials you can add or share one.`
              : "There are no saved credentials yet. You can add them under Credentials."}
          </p>
        ))}
      {auth.mode === "pam" && (
        <PamFields doc={doc} share={share} secret={auth} change={(patch) => set({ ...auth, ...patch })} />
      )}
    </>
  );
}

export function PamFields({
  doc,
  share,
  secret,
  change,
}: {
  doc: Doc;
  share: string | null;
  secret: PamRef;
  change: Change<PamRef>;
}) {
  const providers = doc.providers.filter(within(share));
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<SecretSummary[] | null>(null);
  const [busy, setBusy] = useState(false);
  const provider = providers.find((p) => p.id === secret.providerId);
  if (!providers.length)
    return (
      <p className="note">
        {share
          ? `No provider belongs to ${nameOf(doc, share)} yet. Under PAM and password managers you can add or share one.`
          : "No provider is set up yet. Add your Secret Server, Vault or password manager under PAM and password managers."}
      </p>
    );
  const info = provider && PROVIDERS[provider.kind];
  const search = async (text: string) => {
    setBusy(true);
    setFound(
      (await attempt(() => call<SecretSummary[]>("provider.search", { id: secret.providerId, query: text }))) ?? null,
    );
    setBusy(false);
  };
  return (
    <>
      <SelectField
        label="Provider"
        value={secret.providerId}
        options={[
          ...(provider ? [] : [{ value: secret.providerId, label: "Choose one" }]),
          ...providers.map((p) => ({ value: p.id, label: p.name })),
        ]}
        onChange={(providerId) => {
          change({ providerId, secretId: "", label: "", proxy: false });
          setFound(null);
        }}
      />
      {info?.search && (
        <>
          <div className="with-button" style={{ alignItems: "flex-end" }}>
            <div className="grow">
              <TextField
                label="Search"
                placeholder={provider?.kind === "hashicorpVault" ? "folder/ lists a folder" : "Name of the secret"}
                value={query}
                onChange={setQuery}
              />
            </div>
            <Button disabled={busy} onClick={() => search(query)}>
              <Search size={14} />
              {busy ? "Searching" : "Search"}
            </Button>
          </div>
          {found && (
            <div className="results">
              {found.map((s) => (
                <button
                  key={s.id}
                  type="button"
                  aria-pressed={s.id === secret.secretId}
                  onClick={() => {
                    if (s.folder) {
                      setQuery(s.id);
                      void search(s.id);
                    } else change({ secretId: s.id, label: s.name });
                  }}
                >
                  <span className="ellipsis">
                    {s.name}
                    {s.folder && "/"}
                  </span>
                  <span className="faint ellipsis" style={{ marginLeft: "auto" }}>
                    {[s.path, s.kind].filter(Boolean).join(" · ")}
                  </span>
                </button>
              ))}
              {!found.length && <div className="empty">Nothing found.</div>}
            </div>
          )}
        </>
      )}
      <TextField
        label={info?.idLabel ?? "ID"}
        mono
        placeholder={info?.idHint}
        value={secret.secretId}
        hint={secret.label ? `Selected: ${secret.label}` : undefined}
        onChange={(secretId) => change({ secretId, label: "" })}
      />
      <div className="grid-2">
        <TextField
          label="User name instead (optional)"
          value={secret.username}
          onChange={(username) => change({ username })}
        />
        <TextField label="Domain instead (optional)" value={secret.domain} onChange={(domain) => change({ domain })} />
      </div>
      {(provider?.kind === "secretServer" || provider?.kind === "delineaPlatform") && (
        <Switch
          label="Connect through the proxy of Secret Server"
          hint="Or of the distributed engine at its site, for SSH and RDP. The proxy signs in, so this also works when you may not see the password."
          checked={secret.proxy}
          onChange={(proxy) => change({ proxy })}
        />
      )}
      <p className="note">
        The secret is fetched when you connect, kept in memory for that connection, and never written to the vault.
      </p>
    </>
  );
}

// Route

function Route({ node, change, doc, share }: PartProps) {
  const { via } = node;
  const source = inheritedFrom(doc, node, "via");
  const jumps = doc.nodes.filter(
    (n) => n.protocol === "ssh" && n.kind === "connection" && n.id !== node.id && within(share)(n),
  );
  const set = (next: Via) => change({ via: next });
  const proxy = { host: "", port: 1080, username: "", password: { $secret: false } };
  const pick = (mode: string) => {
    if (mode === "ssh") set({ mode, connectionId: jumps[0]?.id ?? "" });
    else if (mode === "socks5") set({ mode, ...proxy });
    else if (mode === "http") set({ mode, ...proxy, port: 8080 });
    else set({ mode: mode as "inherit" | "direct" });
  };
  return (
    <>
      <SelectField
        label="Connect"
        value={via.mode}
        onChange={pick}
        options={[
          { value: "inherit", label: source ? `Same as ${source.name}` : "Same as the folder" },
          { value: "direct", label: "Directly" },
          { value: "ssh", label: "Through an SSH connection (jump host)" },
          { value: "socks5", label: "Through a SOCKS5 proxy" },
          { value: "http", label: "Through an HTTP proxy" },
        ]}
        hint={
          via.mode === "inherit"
            ? source
              ? describeVia(doc, source.via)
              : "Directly, because no folder above says otherwise."
            : undefined
        }
      />
      {via.mode === "ssh" &&
        (jumps.length ? (
          <SelectField
            label="Jump host"
            value={via.connectionId}
            options={[
              ...(jumps.some((j) => j.id === via.connectionId)
                ? []
                : [{ value: via.connectionId, label: "Choose one" }]),
              ...jumps.map((j) => ({ value: j.id, label: [...pathOf(doc.nodes, j), j.name].join(" / ") })),
            ]}
            onChange={(connectionId) => set({ mode: "ssh", connectionId })}
            hint="It may have a jump host of its own. RDP, VNC and Telnet travel through it too."
          />
        ) : (
          <p className="note">
            Save an SSH connection {share ? `in ${nameOf(doc, share)} ` : ""}first. Then it can be used as a jump host
            here.
          </p>
        ))}
      {(via.mode === "socks5" || via.mode === "http") && (
        <>
          <div className="grid-host">
            <TextField label="Proxy host" mono value={via.host} onChange={(host) => set({ ...via, host })} />
            <NumberField
              label="Port"
              min={1}
              value={via.port || null}
              onChange={(port) => set({ ...via, port: port ?? 0 })}
            />
          </div>
          <div className="grid-2">
            <TextField
              label="User name (optional)"
              value={via.username}
              onChange={(username) => set({ ...via, username })}
            />
            <SecretField
              label="Password (optional)"
              value={via.password}
              onChange={(password) => set({ ...via, password })}
            />
          </div>
        </>
      )}
    </>
  );
}

// Protocol options

const LAYOUTS = [
  { value: "0", label: "Decided by the server" },
  { value: "2055", label: "German (Switzerland)" },
  { value: "4108", label: "French (Switzerland)" },
  { value: "1031", label: "German" },
  { value: "1033", label: "English (US)" },
  { value: "2057", label: "English (UK)" },
  { value: "1036", label: "French" },
  { value: "1040", label: "Italian" },
  { value: "1034", label: "Spanish" },
  { value: "1053", label: "Swedish" },
  { value: "1045", label: "Polish" },
];

function Options({ node, change, doc, share }: PartProps) {
  const ssh = (patch: Partial<Node["ssh"]>) => change({ ssh: { ...node.ssh, ...patch } });
  const rdp = (patch: Partial<Node["rdp"]>) => change({ rdp: { ...node.rdp, ...patch } });
  const vnc = (patch: Partial<Node["vnc"]>) => change({ vnc: { ...node.vnc, ...patch } });
  const terminal = (patch: Partial<Node["terminal"]>) => change({ terminal: { ...node.terminal, ...patch } });
  if (node.protocol === "rdp") {
    const { gateway } = node.rdp;
    const gate = (patch: Partial<typeof gateway>) => rdp({ gateway: { ...gateway, ...patch } });
    return (
      <>
        <Switch
          label="Match the size of the window"
          checked={node.rdp.dynamicSize}
          onChange={(dynamicSize) => rdp({ dynamicSize })}
        />
        {!node.rdp.dynamicSize && (
          <div className="grid-2">
            <NumberField
              label="Width"
              min={200}
              max={8192}
              value={node.rdp.width}
              onChange={(width) => rdp({ width: width ?? 0 })}
            />
            <NumberField
              label="Height"
              min={200}
              max={8192}
              value={node.rdp.height}
              onChange={(height) => rdp({ height: height ?? 0 })}
            />
          </div>
        )}
        <Switch
          label="Share the clipboard"
          hint="Text in both directions. The server can read what you had copied when you last clicked into its desktop, but never a password copied from Postern."
          checked={node.rdp.clipboard}
          onChange={(clipboard) => rdp({ clipboard })}
        />
        <Switch label="Play sound" checked={node.rdp.sound} onChange={(sound) => rdp({ sound })} />
        <Switch
          label="Network Level Authentication"
          hint="Signs in before the desktop is shown. Turn it off only for servers that do not know it."
          checked={node.rdp.nla}
          onChange={(nla) => rdp({ nla })}
        />
        <Switch
          label="Administrative session"
          checked={node.rdp.adminSession}
          onChange={(adminSession) => rdp({ adminSession })}
        />
        <SelectField
          label="Keyboard layout"
          value={String(node.rdp.keyboardLayout)}
          options={LAYOUTS}
          onChange={(v) => rdp({ keyboardLayout: Number(v) })}
        />
        <TextField
          label="Remote Desktop Gateway (optional)"
          mono
          placeholder="gateway.example.com"
          value={gateway.host}
          onChange={(host) => gate({ host })}
        />
        {gateway.host && (
          <>
            <Switch
              label="Try without the gateway first"
              checked={gateway.preferDirect}
              onChange={(preferDirect) => gate({ preferDirect })}
            />
            <SelectField
              label="Login for the gateway"
              value={gateway.credentialId}
              options={[
                { value: "", label: "Same as the server" },
                ...doc.credentials.filter(within(share)).map((c) => ({ value: c.id, label: c.name })),
              ]}
              onChange={(credentialId) => gate({ credentialId })}
            />
          </>
        )}
        <Switch
          label="Use the system's own RDP client"
          hint="Opens Windows App, mstsc or FreeRDP in its own window. That client asks for the password itself."
          checked={node.rdp.external}
          onChange={(external) => rdp({ external })}
        />
      </>
    );
  }
  if (node.protocol === "vnc") {
    return (
      <>
        <Switch
          label="View only"
          hint="Shows the screen without sending keys, clicks or the clipboard."
          checked={node.vnc.viewOnly}
          onChange={(viewOnly) => vnc({ viewOnly })}
        />
        <Switch label="Leave others connected" checked={node.vnc.shared} onChange={(shared) => vnc({ shared })} />
        <SelectField
          label="Picture quality"
          value={String(node.vnc.quality ?? "")}
          options={[
            { value: "", label: "Standard" },
            { value: "9", label: "Best" },
            { value: "4", label: "Lower, for slow links" },
            { value: "1", label: "Lowest" },
          ]}
          onChange={(v) => vnc({ quality: v ? Number(v) : null })}
        />
        <p className="note">
          Many VNC servers encrypt nothing but the password. Send the connection through an SSH jump host when it leaves
          your own network.
        </p>
      </>
    );
  }
  return (
    <>
      {(node.protocol === "ssh" || node.protocol === "sftp") && (
        <>
          {node.protocol === "ssh" && (
            <TextField
              label="Run after connecting (optional)"
              mono
              placeholder="tmux new -As main"
              value={node.ssh.startupCommand}
              onChange={(startupCommand) => ssh({ startupCommand })}
            />
          )}
          <NumberField
            label="Keep alive every (seconds)"
            hint="0 turns it off."
            max={3600}
            value={node.ssh.keepaliveSeconds}
            onChange={(v) => ssh({ keepaliveSeconds: v ?? 0 })}
          />
          {node.protocol === "ssh" && (
            <Switch
              label="Forward the SSH agent"
              hint="Administrators of the server can use your keys while you are connected. A jump host is the safer choice."
              checked={node.ssh.agentForwarding}
              onChange={(agentForwarding) => ssh({ agentForwarding })}
            />
          )}
          <Switch
            label="Compress"
            hint="Helps on slow links only."
            checked={node.ssh.compression}
            onChange={(compression) => ssh({ compression })}
          />
          <Switch
            label="Allow outdated algorithms"
            hint="SHA-1 and CBC ciphers, for old switches and appliances."
            checked={node.ssh.legacyAlgorithms}
            onChange={(legacyAlgorithms) => ssh({ legacyAlgorithms })}
          />
        </>
      )}
      {node.protocol !== "sftp" && (
        <>
          <div className="grid-2">
            <SelectField
              label="Colours"
              value={node.terminal.scheme}
              options={[
                { value: "", label: "As in the settings" },
                ...Object.keys(SCHEMES).map((s) => ({ value: s, label: s })),
              ]}
              onChange={(scheme) => terminal({ scheme })}
            />
            <NumberField
              label="Font size"
              placeholder="As in the settings"
              min={6}
              max={48}
              value={node.terminal.fontSize}
              onChange={(fontSize) => terminal({ fontSize })}
            />
          </div>
          <TextField
            label="Terminal type (optional)"
            mono
            placeholder="xterm-256color"
            value={node.terminal.term}
            onChange={(term) => terminal({ term })}
          />
          <Switch
            label="Record the output to a file"
            hint="Everything the server prints ends up in a plain text log on this computer."
            checked={node.terminal.logSession}
            onChange={(logSession) => terminal({ logSession })}
          />
        </>
      )}
    </>
  );
}

function Tunnels({ forwards, onChange }: { forwards: Forward[]; onChange: (next: Forward[]) => void }) {
  const set = (id: string, patch: Partial<Forward>) =>
    onChange(forwards.map((f) => (f.id === id ? { ...f, ...patch } : f)));
  const add = () =>
    onChange([
      ...forwards,
      {
        id: crypto.randomUUID(),
        name: "",
        kind: "local",
        bindHost: "",
        bindPort: 0,
        targetHost: "localhost",
        targetPort: 80,
        autoStart: true,
      },
    ]);
  return (
    <>
      {forwards.map((f) => (
        <div key={f.id} className="box">
          <div className="row">
            <Segmented
              label="Direction"
              value={f.kind}
              onChange={(kind) => set(f.id, { kind })}
              options={[
                { value: "local", label: "From here" },
                { value: "remote", label: "From the server" },
                { value: "dynamic", label: "SOCKS proxy" },
              ]}
            />
            <span className="grow" />
            <IconButton label="Remove this tunnel" onClick={() => onChange(forwards.filter((x) => x.id !== f.id))}>
              <Trash2 size={15} />
            </IconButton>
          </div>
          <TextField label="Name (optional)" value={f.name} onChange={(name) => set(f.id, { name })} />
          <div className="grid-host">
            <TextField
              label={f.kind === "remote" ? "Listen on (server)" : "Listen on (here)"}
              mono
              placeholder="127.0.0.1"
              value={f.bindHost}
              onChange={(bindHost) => set(f.id, { bindHost })}
            />
            <NumberField
              label="Port"
              placeholder="Any"
              value={f.bindPort || null}
              onChange={(v) => set(f.id, { bindPort: v ?? 0 })}
            />
          </div>
          {f.kind !== "dynamic" && (
            <div className="grid-host">
              <TextField
                label={f.kind === "remote" ? "Forward to (seen from here)" : "Forward to (seen from the server)"}
                mono
                value={f.targetHost}
                onChange={(targetHost) => set(f.id, { targetHost })}
              />
              <NumberField
                label="Port"
                min={1}
                value={f.targetPort || null}
                onChange={(v) => set(f.id, { targetPort: v ?? 0 })}
              />
            </div>
          )}
          <Switch
            label="Start with every session"
            checked={f.autoStart}
            onChange={(autoStart) => set(f.id, { autoStart })}
          />
          {f.bindHost && !["127.0.0.1", "localhost", "::1"].includes(f.bindHost) && (
            <p className="note">Other computers in the network can use this tunnel.</p>
          )}
        </div>
      ))}
      <div>
        <Button onClick={add}>
          <Plus size={14} />
          Add a tunnel
        </Button>
      </div>
    </>
  );
}
