// Sets the crate version in Cargo.toml and in the vpr entry of Cargo.lock (no cargo, no network needed).
//
//   node scripts/release/set-version.mjs <version> [repo-root]
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parse } from "../next-version.mjs";

/** @returns {{toml: string, lock: string}} the new file contents */
export function setVersion(version, toml, lock) {
  if (!parse(version)) throw new Error(`"${version}" is not a valid semver version.`);
  let n = 0;
  const newToml = toml.replace(/^(\[package\]\s*$[\s\S]*?^version\s*=\s*)"[^"]*"/m, (_, head) => (n++, `${head}"${version}"`));
  if (n !== 1) throw new Error("Could not find the version in the [package] table of Cargo.toml.");
  const name = /^\[package\]\s*$[\s\S]*?^name\s*=\s*"([^"]+)"/m.exec(toml)?.[1];
  if (!name) throw new Error("Could not find the package name in Cargo.toml.");
  let m = 0;
  const newLock = lock.replace(new RegExp(`(^name = "${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"\\r?\\nversion = )"[^"]*"`, "m"), (_, head) => (m++, `${head}"${version}"`));
  if (m !== 1) throw new Error(`Could not find the ${name} entry in Cargo.lock.`);
  return { toml: newToml, lock: newLock };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const [version = "", root = path.resolve(import.meta.dirname, "..", "..")] = process.argv.slice(2);
    const files = { toml: path.join(root, "Cargo.toml"), lock: path.join(root, "Cargo.lock") };
    const out = setVersion(version, readFileSync(files.toml, "utf8"), readFileSync(files.lock, "utf8"));
    writeFileSync(files.toml, out.toml);
    writeFileSync(files.lock, out.lock);
    console.log(`Set the version to ${version}`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exit(1);
  }
}
