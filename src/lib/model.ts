import type {
  Auth,
  Credential,
  Doc,
  Login,
  Node,
  Platform,
  PlatformKind,
  Protocol,
  Provider,
  ProviderKind,
  Secret,
  Via,
} from "./types";

export const PROTOCOLS: Record<Protocol, { label: string; short: string; port: number | null; host: boolean }> = {
  ssh: { label: "SSH", short: "SSH", port: 22, host: true },
  sftp: { label: "SFTP", short: "FTP", port: 22, host: true },
  rdp: { label: "RDP", short: "RDP", port: 3389, host: true },
  vnc: { label: "VNC", short: "VNC", port: 5900, host: true },
  telnet: { label: "Telnet", short: "TEL", port: 23, host: true },
  serial: { label: "Serial port", short: "COM", port: null, host: false },
  local: { label: "Local shell", short: "SH", port: null, host: false },
  web: { label: "Web page", short: "WEB", port: null, host: false },
  app: { label: "External program", short: "APP", port: null, host: true },
  guacamole: { label: "Guacamole", short: "GUAC", port: null, host: false },
  proxmox: { label: "Proxmox console", short: "PVE", port: null, host: false },
  container: { label: "Container shell", short: "CTR", port: null, host: false },
  hyperv: { label: "Hyper-V console", short: "HV", port: null, host: false },
};

/** These exist only for what a platform reported. */
export const CONSOLES: Protocol[] = ["guacamole", "proxmox", "container", "hyperv"];

type PlatformInfo = {
  label: string;
  what: string;
  /** An example of its address. Without one it is reached with a command-line program. */
  urlHint?: string;
  /** The program that is run for it. */
  program?: string;
  scope?: { label: string; hint: string };
  area?: { label: string; hint: string };
};
export const PLATFORMS: Record<PlatformKind, PlatformInfo> = {
  guacamole: {
    label: "Guacamole",
    urlHint: "https://guacamole.example.com/guacamole",
    what: "Shows the connections your Guacamole account may use, and opens them here.",
  },
  proxmox: {
    label: "Proxmox VE",
    urlHint: "https://pve.example.com:8006",
    what: "Shows the machines, containers and nodes, with their consoles and power switches.",
  },
  vsphere: {
    label: "vCenter or ESXi",
    urlHint: "https://vcenter.example.com",
    what: "Shows the machines with their power switches, and connects with SSH or RDP.",
  },
  hyperv: {
    label: "Hyper-V",
    what: "Shows the machines of a Hyper-V server with their screens and power switches. Needs the Hyper-V module of PowerShell where it runs.",
    program: "powershell",
    scope: { label: "Server (optional)", hint: "The computer where the program runs" },
  },
  docker: {
    label: "Docker or Podman",
    what: "Shows the containers and opens a shell in them. Uses the docker program.",
    program: "docker",
    scope: { label: "Context (optional)", hint: "The current one" },
  },
  kubernetes: {
    label: "Kubernetes",
    what: "Shows the pods and opens a shell in them. Uses kubectl and the way it signs in.",
    program: "kubectl",
    scope: { label: "Context (optional)", hint: "The current one" },
    area: { label: "Namespace (optional)", hint: "All of them" },
  },
  aws: {
    label: "Amazon EC2",
    what: "Shows the instances, connects with SSH or RDP, and starts and stops them. Uses the aws program and the way it signs in.",
    program: "aws",
    scope: { label: "Profile (optional)", hint: "default" },
    area: { label: "Region (optional)", hint: "eu-central-2" },
  },
  azure: {
    label: "Azure",
    what: "Shows the virtual machines, connects with SSH or RDP, and starts and stops them. Uses the az program and the way it signs in.",
    program: "az",
    scope: { label: "Subscription (optional)", hint: "The current one" },
  },
  gcloud: {
    label: "Google Cloud",
    what: "Shows the virtual machines, connects with SSH or RDP, and starts and stops them. Uses the gcloud program and the way it signs in.",
    program: "gcloud",
    scope: { label: "Project (optional)", hint: "The current one" },
  },
};

export const newPlatform = (kind: PlatformKind): Platform => ({
  kind,
  url: "",
  auth: PLATFORMS[kind].urlHint ? { mode: "inline", ...emptyLogin() } : { mode: "none" },
  ownAuth: null,
  apiToken: false,
  insecure: false,
  autoRefresh: true,
  runOn: null,
  program: "",
  scope: "",
  area: "",
});

export const COLORS = ["#e5675a", "#e58f3e", "#d8b13a", "#5fb878", "#3fb3a9", "#5b9be6", "#8d7fe8", "#d06fb0"];

const none = (): Secret => ({ $secret: false });

export const emptyLogin = (): Login => ({
  username: "",
  domain: "",
  password: none(),
  privateKey: none(),
  passphrase: none(),
  certificate: "",
  useAgent: false,
  totp: none(),
});

export function newNode(kind: Node["kind"], parent: string | null, protocol: Protocol = "ssh"): Node {
  return {
    id: "",
    parent,
    order: 0,
    kind,
    name: "",
    color: null,
    notes: "",
    tags: [],
    favorite: false,
    protocol,
    host: "",
    port: null,
    mac: "",
    auth: { mode: "inherit" },
    via: { mode: "inherit" },
    ssh: {
      startupCommand: "",
      keepaliveSeconds: 30,
      compression: false,
      legacyAlgorithms: false,
      agentForwarding: false,
      forwards: [],
    },
    terminal: { term: "", scheme: "", fontSize: null, logSession: false },
    rdp: {
      dynamicSize: true,
      width: 1600,
      height: 900,
      scale: 100,
      clipboard: true,
      clipboardFiles: true,
      sound: true,
      nla: true,
      adminSession: false,
      keyboardLayout: 0,
      gateway: { host: "", preferDirect: false, credentialId: "" },
      external: false,
      allMonitors: false,
      drives: [],
      printers: false,
      smartCard: false,
      microphone: false,
    },
    vnc: { viewOnly: false, shared: true, quality: null },
    serial: { device: "", baud: 115200, dataBits: 8, parity: "none", stopBits: 1, flow: "none" },
    local: { shell: "", args: [], cwd: "" },
    web: { url: "", systemBrowser: false },
    app: { program: "", args: [] },
    platform: null,
    remote: null,
    share: null,
    ownAuth: null,
    updatedAt: 0,
  };
}

export const newCredential = (): Credential => ({
  id: "",
  name: "",
  notes: "",
  source: { type: "login", ...emptyLogin() },
  share: null,
  updatedAt: 0,
});

export const newProvider = (kind: ProviderKind): Provider => ({
  id: "",
  name: PROVIDERS[kind].label,
  kind,
  url: "",
  method: PROVIDERS[kind].methods[0]?.value ?? "",
  username: "",
  domain: "",
  password: none(),
  clientId: "",
  clientSecret: none(),
  token: none(),
  askOtp: false,
  scope: "",
  namespace: "",
  caPem: "",
  autoCheckIn: true,
  share: null,
  ownLogin: false,
  updatedAt: 0,
});

type ProviderInfo = {
  label: string;
  urlHint: string;
  idLabel: string;
  idHint: string;
  search: boolean;
  methods: { value: string; label: string }[];
};

export const PROVIDERS: Record<ProviderKind, ProviderInfo> = {
  secretServer: {
    label: "Delinea Secret Server",
    urlHint: "https://vault.example.com/SecretServer",
    idLabel: "Secret ID",
    idHint: "1234",
    search: true,
    methods: [
      { value: "password", label: "User name and password" },
      { value: "token", label: "API token" },
    ],
  },
  delineaPlatform: {
    label: "Delinea Platform",
    urlHint: "https://example.delinea.app",
    idLabel: "Secret ID",
    idHint: "1234",
    search: true,
    methods: [],
  },
  hashicorpVault: {
    label: "HashiCorp Vault / OpenBao",
    urlHint: "https://vault.example.com:8200",
    idLabel: "Path",
    idHint: "servers/web01",
    search: true,
    methods: [
      { value: "token", label: "Token" },
      { value: "userpass", label: "User name and password" },
      { value: "ldap", label: "LDAP" },
      { value: "approle", label: "AppRole" },
    ],
  },
  cyberarkPvwa: {
    label: "CyberArk (PVWA)",
    urlHint: "https://pvwa.example.com/PasswordVault",
    idLabel: "Account ID",
    idHint: "12_34",
    search: true,
    methods: [
      { value: "cyberark", label: "CyberArk" },
      { value: "ldap", label: "LDAP" },
      { value: "radius", label: "RADIUS" },
      { value: "windows", label: "Windows" },
    ],
  },
  cyberarkCcp: {
    label: "CyberArk Central Credential Provider",
    urlHint: "https://ccp.example.com",
    idLabel: "Object name",
    idHint: "Operating System-UnixSSH-web01-root",
    search: false,
    methods: [],
  },
  onePassword: { label: "1Password", urlHint: "", idLabel: "Item ID", idHint: "", search: true, methods: [] },
  bitwarden: { label: "Bitwarden", urlHint: "", idLabel: "Item ID", idHint: "", search: true, methods: [] },
};

/** Where a node's inherited setting comes from. `null` means nothing above sets it. */
export function inheritedFrom(doc: Doc, node: Node, key: "auth" | "via"): Node | null {
  const seen = new Set<string>();
  let parent = node.parent;
  while (parent && !seen.has(parent)) {
    seen.add(parent);
    const folder = doc.nodes.find((n) => n.id === parent);
    if (!folder) return null;
    const found = key === "auth" ? (folder.ownAuth ?? folder.auth) : folder.via;
    if (found.mode !== "inherit") return folder;
    // Entries of a shared vault take nothing from the personal folders around it.
    if (folder.share === folder.id) return null;
    parent = folder.parent;
  }
  return null;
}

export function describeAuth(doc: Doc, auth: Auth): string {
  switch (auth.mode) {
    case "inherit":
      return "Inherited";
    case "none":
      return "No login";
    case "prompt":
      return auth.username ? `Asks for ${auth.username}'s password` : "Asks every time";
    case "inline":
      return auth.username || "Password only";
    case "saved":
      return doc.credentials.find((c) => c.id === auth.credentialId)?.name ?? "Missing credential";
    case "pam": {
      const provider = doc.providers.find((p) => p.id === auth.providerId)?.name ?? "Missing provider";
      return `${auth.label || auth.secretId} from ${provider}`;
    }
  }
}

export function describeVia(doc: Doc, via: Via): string {
  switch (via.mode) {
    case "inherit":
      return "Inherited";
    case "direct":
      return "Direct";
    case "ssh":
      return doc.nodes.find((n) => n.id === via.connectionId)?.name ?? "Missing jump host";
    case "socks5":
      return `SOCKS5 ${via.host}:${via.port}`;
    case "http":
      return `HTTP proxy ${via.host}:${via.port}`;
  }
}

export function targetOf(node: Node): string {
  switch (node.protocol) {
    case "guacamole":
      return node.remote?.tags[0]?.toUpperCase() ?? "";
    case "proxmox":
    case "hyperv":
    case "container":
      return node.host;
    case "serial":
      return node.serial.device;
    case "local":
      return node.local.shell || "Default shell";
    case "web":
      return (node.web.url || node.host).replace(/^https:\/\//, "");
    case "app":
      return node.host || node.app.program;
    default:
      return node.port && node.port !== PROTOCOLS[node.protocol].port ? `${node.host}:${node.port}` : node.host;
  }
}
