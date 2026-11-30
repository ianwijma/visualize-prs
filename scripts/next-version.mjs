// Works out the next release version for the Release workflow. No dependencies (plain Node).
//
//   node scripts/next-version.mjs <bump> <release-type> [prerelease-identifier]   prints the next version
//   node scripts/next-version.mjs gt <a> <b>                                       exit 0 when a > b (semver)
//
//   bump:          patch | minor | major
//   release-type:  prerelease | release
//
// Reads the current version from the [package] table of Cargo.toml. Same rules as the owner's other project (clickered):
//
// - `release` makes a stable version, like `npm version <bump>`. On a release candidate that releases it
//   (1.3.0-rc.2 + minor -> 1.3.0).
// - `prerelease` makes a release candidate of that same stable version. If the current version is already a candidate of it,
//   this is the next candidate (1.3.0-rc.0 + minor -> 1.3.0-rc.1); otherwise it is the first one (1.2.3 + minor -> 1.3.0-rc.0).
//
// scripts/next-version.test.mjs covers every combination. Run: node --test scripts/*.test.mjs
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const BUMPS = ["patch", "minor", "major"];
export const RELEASE_TYPES = ["prerelease", "release"];
export const DEFAULT_PRERELEASE_IDENTIFIER = "rc";

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?$/;

/** @returns {{major:number, minor:number, patch:number, pre:(string|number)[]} | null} */
export function parse(v) {
  const m = SEMVER.exec(String(v));
  if (!m) return null;
  return { major: +m[1], minor: +m[2], patch: +m[3], pre: m[4] ? m[4].split(".").map((x) => (/^\d+$/.test(x) ? +x : x)) : [] };
}

const fmt = (p) => `${p.major}.${p.minor}.${p.patch}${p.pre.length ? "-" + p.pre.join(".") : ""}`;

/** semver precedence: -1, 0 or 1. */
export function compare(a, b) {
  const x = parse(a), y = parse(b);
  if (!x || !y) throw new Error(`Not a semver version: ${!x ? a : b}`);
  for (const k of ["major", "minor", "patch"]) if (x[k] !== y[k]) return x[k] < y[k] ? -1 : 1;
  if (!x.pre.length || !y.pre.length) return x.pre.length === y.pre.length ? 0 : x.pre.length ? -1 : 1;
  for (let i = 0; i < Math.max(x.pre.length, y.pre.length); i++) {
    const p = x.pre[i], q = y.pre[i];
    if (p === undefined) return -1;
    if (q === undefined) return 1;
    if (p === q) continue;
    const pn = typeof p === "number", qn = typeof q === "number";
    if (pn !== qn) return pn ? -1 : 1;
    return p < q ? -1 : 1;
  }
  return 0;
}

export const gt = (a, b) => compare(a, b) > 0;

/** `semver.inc(current, bump)`: the stable version a bump leads to (a candidate of it is released by the same bump). */
export function inc(current, bump) {
  const p = parse(current);
  const r = { ...p, pre: [] };
  if (bump === "major") {
    if (!(p.minor === 0 && p.patch === 0 && p.pre.length)) { r.major++; r.minor = 0; r.patch = 0; }
  } else if (bump === "minor") {
    if (!(p.patch === 0 && p.pre.length)) { r.minor++; r.patch = 0; }
  } else if (!p.pre.length) r.patch++;
  return fmt(r);
}

/** The next candidate of a version that already is one: `semver.inc(v, "prerelease", id)`. */
function nextCandidate(current, identifier) {
  const p = parse(current);
  const pre = p.pre;
  let next;
  if (pre[0] === identifier && typeof pre[pre.length - 1] === "number" && pre.length > 1) next = [...pre.slice(0, -1), pre[pre.length - 1] + 1];
  else if (pre[0] === identifier && pre.length === 1) next = [identifier, 0];
  else next = [identifier, 0];
  return fmt({ ...p, pre: next });
}

/**
 * @param {string} current e.g. "1.2.3"
 * @param {string} bump one of BUMPS
 * @param {string} releaseType one of RELEASE_TYPES
 * @param {string} [prereleaseIdentifier] used for prereleases, e.g. "rc"
 * @returns {string} e.g. "1.3.0-rc.0"
 */
export function nextVersion(current, bump, releaseType, prereleaseIdentifier = DEFAULT_PRERELEASE_IDENTIFIER) {
  if (!parse(current)) throw new Error(`Current version "${current}" is not a valid semver version.`);
  if (!BUMPS.includes(bump)) throw new Error(`Unknown version bump "${bump}". Use one of: ${BUMPS.join(", ")}.`);
  if (!RELEASE_TYPES.includes(releaseType)) throw new Error(`Unknown release type "${releaseType}". Use one of: ${RELEASE_TYPES.join(", ")}.`);
  const identifier = prereleaseIdentifier || DEFAULT_PRERELEASE_IDENTIFIER;
  if (!/^[0-9A-Za-z-]+$/.test(identifier)) throw new Error(`Prerelease identifier "${identifier}" may only contain letters, digits and hyphens.`);
  // SemVer forbids leading zeros in a numeric identifier ("01").
  if (!parse(`0.0.0-${identifier}`)) throw new Error(`Prerelease identifier "${identifier}" is not valid in a semver version.`);

  const target = inc(current, bump);
  if (releaseType === "release") return target;

  const p = parse(current);
  const next = p.pre.length > 0 && `${p.major}.${p.minor}.${p.patch}` === target ? nextCandidate(current, identifier) : `${target}-${identifier}.0`;
  if (!parse(next)) throw new Error(`Cannot make the next prerelease of ${current}.`);
  // A new identifier can sort before the current one (1.3.0-rc.2 -> 1.3.0-beta.0): never go backwards.
  if (!gt(next, current)) {
    throw new Error(`The next prerelease ${next} is not newer than ${current}. Use a prerelease identifier that sorts after the current one, or a bigger version bump.`);
  }
  return next;
}

/** The version in the [package] table of a Cargo.toml text. */
export function cargoVersion(text) {
  const pkg = /^\[package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(text);
  const m = pkg && /^version\s*=\s*"([^"]+)"\s*$/m.exec(pkg[1]);
  if (!m) throw new Error("No version in the [package] table of Cargo.toml.");
  return m[1];
}

// Run as a script (not when the tests import it).
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const [a = "", b = "", c] = process.argv.slice(2);
    if (a === "gt") {
      process.exit(gt(b, c) ? 0 : 1);
    }
    const cargo = path.resolve(import.meta.dirname, "..", "Cargo.toml");
    console.log(nextVersion(cargoVersion(readFileSync(cargo, "utf8")), a, b, c));
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exit(2);
  }
}
