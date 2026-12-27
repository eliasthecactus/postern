// One version for the whole project. Cargo.toml is the source, package.json follows it.
//   node scripts/version.mjs 1.2.3          sets it everywhere and starts a changelog section
//   node scripts/version.mjs --check [x]    fails if the files disagree (or are not at x)
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const read = (path) => readFileSync(path, "utf8");
const SEMVER = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;
const CARGO = /(\[workspace\.package\]\nversion = ")([^"]+)(")/;

const fail = (text) => {
  console.error(text);
  process.exit(1);
};

const [first, wanted] = process.argv.slice(2);
if (first === "--check") {
  const found = {
    "Cargo.toml": CARGO.exec(read("Cargo.toml"))?.[2],
    "package.json": JSON.parse(read("package.json")).version,
    "package-lock.json": JSON.parse(read("package-lock.json")).version,
  };
  const expected = wanted ?? found["Cargo.toml"];
  for (const [file, version] of Object.entries(found))
    if (version !== expected) fail(`${file} is at ${version}, not ${expected}`);
  console.log(expected);
} else {
  if (!SEMVER.test(first ?? "")) fail("usage: node scripts/version.mjs <version> | --check [version]");
  writeFileSync("Cargo.toml", read("Cargo.toml").replace(CARGO, `$1${first}$3`));
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  execFileSync(npm, ["version", first, "--no-git-tag-version", "--allow-same-version"], {
    stdio: "ignore",
    shell: process.platform === "win32",
  });
  execFileSync("cargo", ["update", "--workspace", "--offline"], { stdio: "ignore" });
  const log = read("CHANGELOG.md");
  if (!log.includes(`## [${first}]`)) {
    const today = new Date().toISOString().slice(0, 10);
    writeFileSync("CHANGELOG.md", log.replace("## [Unreleased]\n", `## [Unreleased]\n\n## [${first}] - ${today}\n`));
  }
  console.log(`Now at ${first}. Review the changelog, commit, then: git tag v${first} && git push --follow-tags`);
}
