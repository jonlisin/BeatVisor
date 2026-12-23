// Update checking for BeatVisor.
import { t } from "../shared/i18n";
//
// Two tiers, because the two answers need different things:
//   1. inside Tauri, the updater plugin asks the release feed for `latest.json`. When it finds a
//      newer signed build it hands back a handle we can download and install in place.
//   2. anywhere else — browser preview, or a release published without updater artifacts — we fall
//      back to the public GitHub Releases API, which can only tell us that a version exists and
//      where to download it by hand.
//
// Nothing here sends local data: one GET of public release metadata, nothing else.

const REPO = "jonlisin/BeatVisor";
const RELEASE_API = `https://api.github.com/repos/${REPO}/releases/latest`;
export const RELEASE_PAGE = `https://github.com/${REPO}/releases/latest`;
const TIMEOUT_MS = 8000;

export type UpdateCheck =
  | { kind: "latest"; current: string; latest: string }
  | { kind: "update"; current: string; latest: string; url: string; canInstall: boolean }
  | { kind: "error"; message: string };

export type InstallProgress = {
  /** 0–1, or null while the server has not reported a content length yet. */
  ratio: number | null;
  downloaded: number;
  total: number | null;
};

type PendingUpdate = {
  version: string;
  downloadAndInstall: (callback: (event: unknown) => void) => Promise<void>;
};

const isTauri = () => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Handle from the updater plugin, kept so the install button does not need to re-check. */
let pending: PendingUpdate | null = null;
/** Last answer, so switching tabs away and back does not lose it. */
let cached: UpdateCheck | null = null;
/** Why the in-app updater could not be used, kept for the About page tooltip. */
let updaterError: string | null = null;

export function cachedUpdateResult(): UpdateCheck | null {
  return cached;
}

export function hasPendingInstall(): boolean {
  return pending !== null;
}

/** The reason the last in-app check fell back to the public API, if it did. */
export function lastUpdaterError(): string | null {
  return updaterError;
}

/** Direct link to the installer for a version, used when the app cannot install it itself. */
export function installerUrl(version: string): string {
  const tag = `v${version.replace(/^v/i, "")}`;
  return `https://github.com/${REPO}/releases/download/${tag}/BeatVisor_${version}_x64-setup.exe`;
}

function parse(version: string): [number, number, number] {
  const parts = version
    .trim()
    .replace(/^v/i, "")
    .split(/[.+-]/)
    .slice(0, 3)
    .map((part) => {
      const value = Number.parseInt(part, 10);
      return Number.isFinite(value) ? value : 0;
    });
  return [parts[0] ?? 0, parts[1] ?? 0, parts[2] ?? 0];
}

/** Negative when `a` is older than `b`, positive when newer, 0 when equal. */
export function compareVersions(a: string, b: string): number {
  const left = parse(a);
  const right = parse(b);
  for (let i = 0; i < 3; i += 1) {
    if (left[i] !== right[i]) return left[i] - right[i];
  }
  return 0;
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

export function describeProgress(progress: InstallProgress): string {
  const percent = progress.ratio === null ? null : Math.round(progress.ratio * 100);
  if (progress.total === null) {
    return percent === null
    ? t("正在下载 {bytes}", { bytes: formatBytes(progress.downloaded) })
    : t("正在下载 {percent}%", { percent });
  }
  return t("正在下载 {percent}%（{bytes} / {total}）", {
      percent: percent ?? 0,
      bytes: formatBytes(progress.downloaded),
      total: formatBytes(progress.total),
    });
}

/** Tier 1: the updater plugin, which can also install. Resolves null when it is unusable. */
async function checkViaUpdater(current: string): Promise<UpdateCheck | null> {
  if (!isTauri()) return null;
  try {
    const { check } = await import("@tauri-apps/plugin-updater");
    const update = await check();
    updaterError = null;
    if (!update) {
      pending = null;
      return { kind: "latest", current, latest: current };
    }
    const latest = String(update.version).replace(/^v/i, "");
    if (compareVersions(latest, current) <= 0) {
      pending = null;
      return { kind: "latest", current, latest };
    }
    pending = {
      version: latest,
      downloadAndInstall: (callback) => update.downloadAndInstall(callback),
    };
    return { kind: "update", current, latest, url: installerUrl(latest), canInstall: true };
  } catch (error) {
    // No `latest.json` in the current release, bad signature, blocked network — the
    // reason is remembered so the About page can explain the fallback, and the caller
    // gets one more try before giving up on in-app installation.
    pending = null;
    updaterError = error instanceof Error ? error.message : String(error);
    return null;
  }
}

/** Tier 2: public API only. Tells us a version exists, not how to install it. */
async function checkViaApi(current: string): Promise<UpdateCheck> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), TIMEOUT_MS);
  try {
    const response = await fetch(RELEASE_API, {
      headers: { Accept: "application/vnd.github+json" },
      cache: "no-store",
      signal: controller.signal,
    });
    if (response.status === 404) return { kind: "error", message: t("仓库尚未发布正式版本") };
    if (!response.ok) return { kind: "error", message: t("更新服务返回异常（{status}）", { status: response.status }) };
    const payload = (await response.json()) as { tag_name?: string; html_url?: string };
    const latest = (payload.tag_name ?? "").trim().replace(/^v/i, "");
    if (!latest) return { kind: "error", message: t("更新信息格式异常") };
    return compareVersions(latest, current) > 0
      ? { kind: "update", current, latest, url: payload.html_url || RELEASE_PAGE, canInstall: false }
      : { kind: "latest", current, latest };
  } catch {
    return { kind: "error", message: t("无法连接更新服务，请检查网络后重试") };
  } finally {
    clearTimeout(timer);
  }
}

export async function checkForUpdates(current: string): Promise<UpdateCheck> {
  // Two attempts: the plugin talks to GitHub from Rust, which can lose the first
  // request right after launch (network not up, proxy handshake, TLS warm-up).
  let installed = await checkViaUpdater(current);
  if (!installed) {
    await new Promise((resolve) => setTimeout(resolve, 600));
    installed = await checkViaUpdater(current);
  }
  const result = installed ?? (await checkViaApi(current));
  // A version found through the public API cannot be installed in place, so it is
  // never cached: the next check asks the updater plugin again instead of showing a
  // download-page button forever.
  cached = result.kind === "update" && !result.canInstall ? null : result;
  return result;
}

/** Downloads, installs and relaunches. Only valid after an update with `canInstall`. */
export async function installPendingUpdate(onProgress: (progress: InstallProgress) => void): Promise<void> {
  if (!pending) throw new Error(t("没有可安装的更新"));
  let total: number | null = null;
  let downloaded = 0;
  await pending.downloadAndInstall((event) => {
    const payload = event as { event?: string; data?: { contentLength?: number; chunkLength?: number } };
    if (payload.event === "Started") {
      total = typeof payload.data?.contentLength === "number" ? payload.data.contentLength : null;
      onProgress({ ratio: total ? 0 : null, downloaded, total });
      return;
    }
    if (payload.event === "Progress") {
      downloaded += payload.data?.chunkLength ?? 0;
      onProgress({ ratio: total ? Math.min(downloaded / total, 1) : null, downloaded, total });
      return;
    }
    if (payload.event === "Finished") {
      onProgress({ ratio: 1, downloaded, total });
    }
  });
  pending = null;
  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
}

/** Opens a release page in the system browser, falling back to a plain tab outside Tauri. */
export async function openReleasePage(url: string): Promise<boolean> {
  if (isTauri()) {
    try {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(url);
      return true;
    } catch {
      // fall through to a plain tab
    }
  }
  return Boolean(window.open(url, "_blank", "noopener,noreferrer"));
}
