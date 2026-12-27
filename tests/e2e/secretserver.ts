import { createServer, type Server } from "node:http";
import { api } from "./util";

type Launcher = { launcherId: number; launcherName: string };
const SSH: Launcher = { launcherId: 9, launcherName: "PuTTY" };
const RDP: Launcher = { launcherId: 1, launcherName: "Remote Desktop" };
const field = (slug: string, itemValue: string) => ({ slug, fieldName: slug, itemValue, isFile: false });

const FOLDERS = [
  { id: 1, folderName: "Customers", parentFolderId: -1 },
  { id: 2, folderName: "Linux", parentFolderId: 1 },
  { id: 3, folderName: "Windows", parentFolderId: 1 },
  { id: 4, folderName: "Personal", parentFolderId: -1 },
];

/** The records of a Secret Server. Its machines are the test bed. */
export const SECRETS = [
  {
    ...{ id: 21, name: "web01 root", folderId: 2, folderPath: "\\Customers\\Linux", hasLauncher: true },
    ...{ secretTemplateName: "Unix Account (SSH)", launchers: [SSH] },
    items: [field("machine", "127.0.0.1:2201"), field("username", "demo"), field("password", "demo-pass")],
  },
  {
    ...{ id: 22, name: "db01 behind the engine", folderId: 2, folderPath: "\\Customers\\Linux", hasLauncher: true },
    ...{ secretTemplateName: "Unix Account (SSH)", launchers: [SSH], proxyEnabled: true, siteId: 5 },
    items: [field("machine", "db01.inside"), field("username", "root"), field("password", "the real one")],
  },
  {
    ...{ id: 31, name: "Domain admin", folderId: 3, folderPath: "\\Customers\\Windows", hasLauncher: true },
    ...{ secretTemplateName: "Active Directory Account", launchers: [RDP, SSH] },
    items: [field("domain", "CORP"), field("username", "demo"), field("password", "demo-pass")],
  },
  {
    ...{ id: 41, name: "Door code", folderId: 4, folderPath: "\\Personal", hasLauncher: false },
    ...{ secretTemplateName: "PIN", launchers: [] },
    items: [field("password", "1234")],
  },
];

/** A small Secret Server, as its API is documented. Returns what it was asked for, and `more` answers can be added. */
export async function secretServer(port: number, more: Record<string, (url: URL) => unknown> = {}) {
  const asked: string[] = [];
  const server: Server = createServer((request, response) => {
    let body = "";
    request.on("data", (part) => {
      body += part;
    });
    request.on("end", () => {
      const url = new URL(request.url ?? "/", "http://localhost");
      asked.push(`${request.method} ${url.pathname}${url.search}`);
      const [status, answer] = reply(request.method ?? "", url, body, request.headers.authorization);
      response.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(answer));
    });
  });
  const reply = (method: string, url: URL, body: string, login?: string): [number, unknown] => {
    const path = url.pathname;
    if (path === "/oauth2/token") {
      const ok = new URLSearchParams(body).get("password") === "ss-pass";
      return ok ? [200, { access_token: "tok", expires_in: 1200 }] : [400, { error: "Login failed." }];
    }
    if (login !== "Bearer tok") return [401, { message: "Sign in first." }];
    const extra = more[path];
    if (extra) return [200, extra(url)];
    const query = (name: string) => url.searchParams.get(name);
    if (path === "/api/v1/folders") return [200, { records: FOLDERS, hasNext: false }];
    if (path === "/api/v2/secrets") {
      const [folder, text] = [query("filter.folderId"), query("filter.searchText")?.toLowerCase()];
      const records = SECRETS.filter(
        (s) => (!folder || s.folderId === Number(folder)) && (!text || s.name.toLowerCase().includes(text)),
      ).map(({ items, launchers, ...summary }) => summary);
      return [200, { records, hasNext: false }];
    }
    if (path === "/api/v2/launchers/secret")
      return [200, { records: SECRETS.find((s) => s.id === Number(query("filter.secretId")))?.launchers }];
    if (method === "POST" && path === "/api/v1/secrets/sshproxy") {
      const { machine, siteId } = JSON.parse(body);
      if (machine !== "db01.inside" || siteId !== 5) return [400, { message: "Wrong machine or site." }];
      return [200, { host: "127.0.0.1", port: 2201, username: "demo", password: "demo-pass" }];
    }
    const secret = SECRETS.find((s) => path === `/api/v1/secrets/${s.id}`);
    return secret ? [200, secret] : [404, { message: "There is no such thing." }];
  };
  await new Promise<void>((resolve) => server.listen(port, "127.0.0.1", resolve));
  return { asked, more, stop: () => server.close() };
}

export const addServer = (port: number, more: object = {}) =>
  api<string>("item.save", {
    collection: "providers",
    item: {
      ...{ name: "Secret Server", kind: "secretServer", method: "password", url: `http://127.0.0.1:${port}` },
      ...{ username: "ada", password: { $secret: "ss-pass" }, ...more },
    },
  });
