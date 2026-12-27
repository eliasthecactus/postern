import { defineConfig } from "vitepress";

const repository = "https://github.com/eliasthecactus/postern";

export default defineConfig({
  title: "Postern",
  description: "A remote connection manager for SSH, RDP, VNC and more, with an encrypted vault and PAM logins.",
  base: "/postern/",
  cleanUrls: true,
  lastUpdated: true,
  head: [
    ["link", { rel: "icon", href: "/postern/icon.png" }],
    ["meta", { property: "og:title", content: "Postern" }],
    [
      "meta",
      { property: "og:description", content: "SSH, RDP, VNC and more in one window. Encrypted vault, PAM logins." },
    ],
    ["meta", { property: "og:image", content: "https://eliasthecactus.github.io/postern/screens/main-dark.webp" }],
  ],
  themeConfig: {
    logo: "/icon.png",
    search: { provider: "local" },
    socialLinks: [{ icon: "github", link: repository }],
    editLink: { pattern: `${repository}/edit/main/docs/:path`, text: "Suggest a change to this page" },
    outline: [2, 3],
    nav: [
      { text: "Guide", link: "/guide/install" },
      { text: "Security", link: "/security" },
      { text: "Download", link: `${repository}/releases/latest` },
    ],
    sidebar: [
      {
        text: "Getting started",
        items: [
          { text: "Install", link: "/guide/install" },
          { text: "First steps", link: "/guide/first-steps" },
          { text: "Move from another tool", link: "/guide/import" },
          { text: "Everyday use", link: "/guide/everyday" },
          { text: "From the command line", link: "/guide/command-line" },
        ],
      },
      {
        text: "Connections",
        items: [
          { text: "SSH", link: "/connect/ssh" },
          { text: "Files (SFTP)", link: "/connect/sftp" },
          { text: "Remote desktop (RDP)", link: "/connect/rdp" },
          { text: "VNC", link: "/connect/vnc" },
          { text: "Serial, Telnet and others", link: "/connect/others" },
          { text: "Guacamole, Proxmox, vCenter", link: "/connect/platforms" },
          { text: "Jump hosts, proxies, tunnels", link: "/connect/routes" },
        ],
      },
      {
        text: "Logins",
        items: [
          { text: "How logins work", link: "/logins/" },
          { text: "Delinea", link: "/logins/delinea" },
          { text: "CyberArk", link: "/logins/cyberark" },
          { text: "HashiCorp Vault and OpenBao", link: "/logins/vault" },
          { text: "1Password and Bitwarden", link: "/logins/password-managers" },
        ],
      },
      {
        text: "Working together",
        items: [
          { text: "Shared vaults", link: "/share/" },
          { text: "Run the server", link: "/share/server" },
        ],
      },
      {
        text: "Reference",
        items: [
          { text: "Security", link: "/security" },
          { text: "The vault file", link: "/vault-file" },
          { text: "Keyboard shortcuts", link: "/shortcuts" },
          { text: "When something does not work", link: "/troubleshooting" },
          { text: "Changelog", link: "/changelog" },
        ],
      },
      {
        text: "Development",
        items: [
          { text: "How it is built", link: "/develop/architecture" },
          { text: "How shared vaults work", link: "/develop/sharing" },
          { text: "Releasing", link: "/develop/releasing" },
        ],
      },
    ],
    footer: { message: "Released under the MIT License." },
  },
});
