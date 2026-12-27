// The JSON the engine speaks. It mirrors crates/core/src/model.rs.

export type Protocol =
  | "ssh"
  | "sftp"
  | "rdp"
  | "vnc"
  | "telnet"
  | "serial"
  | "local"
  | "web"
  | "app"
  | "guacamole"
  | "proxmox"
  | "container"
  | "hyperv";

/** From the engine: `true` or `false` says whether a value is stored. To the engine: `true` keeps it, text replaces it. */
export type Secret = { $secret: boolean | string };

export type Login = {
  username: string;
  domain: string;
  password: Secret;
  privateKey: Secret;
  passphrase: Secret;
  /** What an authority says about the key, in the format of OpenSSH. Not secret. */
  certificate: string;
  useAgent: boolean;
  totp: Secret;
};

export type PamRef = {
  providerId: string;
  secretId: string;
  label: string;
  username: string;
  domain: string;
  proxy: boolean;
};

export type Auth =
  | { mode: "inherit" }
  | { mode: "none" }
  | { mode: "prompt"; username: string }
  | ({ mode: "inline" } & Login)
  | { mode: "saved"; credentialId: string }
  | ({ mode: "pam" } & PamRef);

type Proxy = { host: string; port: number; username: string; password: Secret };
export type Via =
  | { mode: "inherit" }
  | { mode: "direct" }
  | { mode: "ssh"; connectionId: string }
  | ({ mode: "socks5" } & Proxy)
  | ({ mode: "http" } & Proxy);

export type Forward = {
  id: string;
  name: string;
  kind: "local" | "remote" | "dynamic";
  bindHost: string;
  bindPort: number;
  targetHost: string;
  targetPort: number;
  autoStart: boolean;
};

export type PlatformKind =
  "guacamole" | "proxmox" | "vsphere" | "hyperv" | "docker" | "kubernetes" | "aws" | "azure" | "gcloud";
/** Makes a folder show the machines of another system. */
export type Platform = {
  kind: PlatformKind;
  url: string;
  auth: Auth;
  /** In a shared vault: a login only this vault knows. */
  ownAuth: Auth | null;
  apiToken: boolean;
  insecure: boolean;
  autoRefresh: boolean;
  /** The SSH connection on whose server the command-line program runs. Without one it runs here. */
  runOn: string | null;
  /** Another program than the usual one. */
  program: string;
  /** Context, profile, subscription, project or server. */
  scope: string;
  /** Namespace or region. */
  area: string;
};
export type Drive = { name: string; path: string; readOnly: boolean };
/** What an entry is on the platform it came from. */
export type Remote = {
  platformId: string;
  id: string;
  kind: "vm" | "container" | "node" | "connection" | "group";
  name: string;
  host: string;
  tags: string[];
};
export type Power = "on" | "off" | "suspended";

export type Node = {
  id: string;
  parent: string | null;
  order: number;
  kind: "folder" | "connection";
  name: string;
  color: string | null;
  notes: string;
  tags: string[];
  favorite: boolean;
  protocol: Protocol;
  host: string;
  port: number | null;
  mac: string;
  auth: Auth;
  via: Via;
  ssh: {
    startupCommand: string;
    keepaliveSeconds: number;
    compression: boolean;
    legacyAlgorithms: boolean;
    agentForwarding: boolean;
    forwards: Forward[];
  };
  terminal: { term: string; scheme: string; fontSize: number | null; logSession: boolean };
  rdp: {
    dynamicSize: boolean;
    width: number;
    height: number;
    scale: number;
    clipboard: boolean;
    clipboardFiles: boolean;
    sound: boolean;
    nla: boolean;
    adminSession: boolean;
    keyboardLayout: number;
    gateway: { host: string; preferDirect: boolean; credentialId: string };
    external: boolean;
    allMonitors: boolean;
    drives: Drive[];
    printers: boolean;
    smartCard: boolean;
    microphone: boolean;
  };
  vnc: { viewOnly: boolean; shared: boolean; quality: number | null };
  serial: { device: string; baud: number; dataBits: number; parity: string; stopBits: number; flow: string };
  local: { shell: string; args: string[]; cwd: string };
  web: { url: string; systemBrowser: boolean };
  app: { program: string; args: string[] };
  platform: Platform | null;
  remote: Remote | null;
  /** The shared vault this belongs to. */
  share: string | null;
  ownAuth: Auth | null;
  updatedAt: number;
};

export type Credential = {
  id: string;
  name: string;
  notes: string;
  source: ({ type: "login" } & Login) | ({ type: "pam" } & PamRef);
  share: string | null;
  updatedAt: number;
};

export type ProviderKind =
  "secretServer" | "delineaPlatform" | "hashicorpVault" | "cyberarkPvwa" | "cyberarkCcp" | "onePassword" | "bitwarden";

export type Provider = {
  id: string;
  name: string;
  kind: ProviderKind;
  url: string;
  method: string;
  username: string;
  domain: string;
  password: Secret;
  clientId: string;
  clientSecret: Secret;
  token: Secret;
  askOtp: boolean;
  scope: string;
  namespace: string;
  caPem: string;
  autoCheckIn: boolean;
  share: string | null;
  /** In a shared vault: everyone signs in with their own account. */
  ownLogin: boolean;
  updatedAt: number;
};

export type Snippet = {
  id: string;
  name: string;
  body: string;
  tags: string[];
  sendEnter: boolean;
  share: string | null;
  updatedAt: number;
};

export type KnownHost = {
  id: string;
  scheme: string;
  host: string;
  port: number;
  algorithm: string;
  fingerprint: string;
  addedAt: number;
};

export type HistoryEntry = {
  id: string;
  nodeId: string;
  name: string;
  protocol: Protocol;
  target: string;
  username: string;
  startedAt: number;
  endedAt: number | null;
  outcome: string;
};

export type Role = "viewer" | "editor" | "owner";
export type Member = { name: string; role: Role; since: number; active: boolean; code: string };
export type Invite = { role: Role; approval: boolean; uses: number | null; expires: number; at: number };
/** A vault that is shared with others. The folder at its top has the same id. */
export type Share = {
  id: string;
  name: string;
  server: string;
  me: string;
  /** Our own code, to compare with an owner. */
  code: string;
  waiting: boolean;
  roster: { members: Record<string, Member>; invites: Record<string, Invite> };
  /** The invites whose code is known here. */
  invites: Record<string, Secret>;
};
export type JoinRequest = { id: string; name: string; at: number; code: string; role: Role };
export type ShareState = {
  id: string;
  state: "connecting" | "online" | "offline" | "waiting" | "refused" | "problem" | "ended";
  message?: string;
  /** What could not be sent, and why. Everything else went through. */
  stuck?: string;
  requests?: JoinRequest[];
};

/** What a tab shows: one session, or two halves. */
export type Pane =
  { nodeId: string; view?: How; protocol?: Protocol } | { dir: "row" | "column"; ratio: number; a: Pane; b: Pane };
/** Another way to open a connection than the usual one. */
export type How = "sftp" | "tunnel" | "text" | "logs" | "enhanced";
export type Workspace = { id: string; name: string; tabs: Pane[]; updatedAt: number };
/** Things that were deleted together. */
export type Trashed = { id: string; at: number; names: string[]; count: number };

export type Doc = {
  name: string;
  nodes: Node[];
  credentials: Credential[];
  providers: Provider[];
  snippets: Snippet[];
  knownHosts: KnownHost[];
  history: HistoryEntry[];
  shares: Share[];
  workspaces: Workspace[];
  /** The latest first. */
  trash: Trashed[];
};

export type Status = {
  vaultPath: string;
  vaultExists: boolean;
  unlocked: boolean;
  /** Nothing in it is saved, because it was opened without a vault. */
  temporary: boolean;
  /** Changes when another vault is opened, which ends the sessions of the one before. */
  owner: number;
  deviceUnlock: boolean;
  /** "Touch ID" or "Windows Hello", when this computer has it. */
  biometry: string | null;
  biometricUnlock: boolean;
  recentVaults: string[];
  version: string;
  platform: string;
};

/** What was asked for on the command line. */
export type Invocation = {
  address: string | null;
  open: string | null;
  view: "sftp" | "tunnel" | null;
  vault: string | null;
  withoutVault: boolean;
  /** A link from the website of a Secret Server. */
  website: string | null;
};

/** What the website of a Secret Server probably wanted to open, the most likely secret first. */
export type Offer = { provider: string; secrets: SecretSummary[]; sure: boolean; host: string };

export type UiSettings = {
  theme: "system" | "dark" | "light";
  scheme: string;
  fontSize: number;
  fontFamily: string;
  scrollback: number;
  cursor: "block" | "bar" | "underline";
  copyOnSelect: boolean;
  pasteWarning: boolean;
  autoReconnect: boolean;
  confirmClose: boolean;
  probeHosts: boolean;
  checkUpdates: boolean;
  commandAsControl: boolean;
  /** What happens when `sudo` asks for a password that is known. */
  sudo: "offer" | "type" | "off";
  /** Open the tabs of the last time without being asked. */
  restoreTabs: boolean;
  /** File lists show this computer next to the server. */
  filesBeside: boolean;
  sidebarWidth: number;
  sidebarHidden: boolean;
  collapsed: string[];
};

export type Settings = {
  autoLockMinutes: number;
  lockWithComputer: boolean;
  clipboardClearSeconds: number;
  logDir: string | null;
  /** Recordings are plain text instead of encrypted. */
  logsReadable: boolean;
  /** The program for files of a server. Empty for the usual one. */
  editor: string;
  ui: UiSettings;
};

export type PromptField = {
  name: string;
  label: string;
  secret: boolean;
  value: string;
  optional: boolean;
  options: string[];
};
export type Prompt =
  | { type: "fields"; title: string; message: string; fields: PromptField[] }
  | { type: "confirm"; title: string; message: string; detail: string; confirm: string }
  | { type: "choice"; title: string; message: string; detail: string; choices: { value: string; label: string }[] }
  | {
      type: "identity";
      scheme: string;
      host: string;
      port: number;
      algorithm: string;
      fingerprint: string;
      known: string[];
      detail: string;
    };
export type PendingPrompt = { id: string; sessionId: string | null; prompt: Prompt };

export type Transfer = {
  id: string;
  /** The sessions it reads from and writes to. */
  sessionIds: string[];
  name: string;
  direction: "upload" | "download" | "copy" | "edit";
  done: number;
  total: number;
  state: "running" | "done" | "failed" | "cancelled";
  message: string;
};

/** How one server answered a command that went to many. */
export type RunAnswer = {
  id: string;
  nodeId: string;
  state: "running" | "done" | "failed" | "cancelled";
  output?: string;
  /** There was more output than is kept. */
  cut?: boolean;
  status?: number | null;
  message?: string;
};

export type Recording = {
  id: string;
  nodeId: string;
  name: string;
  target: string;
  username: string;
  protocol: Protocol;
  startedAt: number;
  endedAt: number | null;
  cols: number;
  rows: number;
  size: number;
};

export type FileEntry = {
  name: string;
  path: string;
  kind: "dir" | "file" | "link" | "other";
  size: number;
  modified: number | null;
  mode: number | null;
  owner: string;
};

export type SecretSummary = { id: string; name: string; path: string; kind: string; folder: boolean; launch: boolean };

export type ImportPreview = {
  format: string;
  connections: number;
  folders: number;
  credentials: number;
  providers: number;
  snippets: number;
  secrets: number;
  protocols: { protocol: Protocol; count: number }[];
  sample: { name: string; protocol: Protocol; host: string }[];
  notes: string[];
};

export type OpenRequest = {
  nodeId?: string;
  node?: Node;
  view?: How;
  protocol?: Protocol;
  timezone?: string;
  cols?: number;
  rows?: number;
  width?: number;
  height?: number;
  scale?: number;
};

export type SessionEvent =
  | {
      type: "status";
      state: "connecting" | "connected" | "closed" | "failed";
      message?: string;
      code?: string;
      username?: string;
      /** A password for `sudo` is at hand. */
      password?: boolean;
    }
  | { type: "banner" | "notice"; message: string }
  | { type: "exit"; status: number }
  | { type: "forward"; id: string; state: "listening" | "failed"; message: string; port: number }
  /** Files were copied on the remote desktop. None means that there is nothing to fetch any more. */
  | { type: "copied"; names: string[]; bytes: number; count: number }
  | { type: "recording"; on: boolean }
  | { type: "size"; width: number; height: number }
  | { type: "pointer"; style: "default" | "none" }
  | { type: "rfb" }
  | { type: "guacamole" };

export type ApiError = { code: string; message: string };
