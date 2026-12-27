// Prints the changelog section of one version. It becomes the release notes, on GitHub and in the app.
import { readFileSync } from "node:fs";

const version = process.argv[2];
const sections = readFileSync("CHANGELOG.md", "utf8").split(/^## /m);
const section = sections.find((s) => s.startsWith(`[${version}]`));
const body = section
  ?.split("\n")
  .slice(1)
  .join("\n")
  .replace(/^\[.*\]: .*$/gm, "")
  .trim();
if (!body) {
  console.error(`CHANGELOG.md has no notes for ${version}`);
  process.exit(1);
}
console.log(body);
