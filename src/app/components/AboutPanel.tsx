// The About page: what the program is, who made it, what it promises not to do, and the version
// it is running — plus the live release check that compares against the newest GitHub release.
// Two columns: identity + version on the left, acknowledgements and the author's statement on the
// right, so the whole page fits the fixed 552 × 552 window without scrolling.

import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { GlassButton, GlassCard } from "@/components/liquid-glass";
import { cachedUpdateResult, checkForUpdates, describeProgress, hasPendingInstall, installPendingUpdate, installerUrl, lastUpdaterError, openReleasePage, type InstallProgress, type UpdateCheck } from "../update-check";
import { t } from "../../shared/i18n";
import appIcon from "../../../src-tauri/icons/128x128.png";

type AboutPanelProps = {
  version: string;
  /** Latest version found by the launch check, if any — highlights the action button. */
  notice?: string | null;
  onStatus: (message: string) => void;
};

/** Label/value line used by the identity and version blocks. */
function InfoRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-2 border-b border-white/[0.06] py-[2px] last:border-0">
      <span className="shrink-0 text-[10.5px] text-[color:var(--tx-3)]">{label}</span>
      {/* Values may be longer than the row at the larger font: let them wrap instead of
          cutting the product name off with an ellipsis. */}
      <span className="min-w-0 text-right text-[11.5px] leading-tight font-semibold text-[color:var(--tx-hi)]" title={typeof children === "string" ? children : undefined}>
        {children}
      </span>
    </div>
  );
}

export function AboutPanel({ version, notice, onStatus }: AboutPanelProps) {
  const [phase, setPhase] = useState<"idle" | "checking" | "installing" | "settled">(() =>
    cachedUpdateResult() ? "settled" : "idle",
  );
  const [result, setResult] = useState<UpdateCheck | null>(() => cachedUpdateResult());
  const [progress, setProgress] = useState<InstallProgress | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => () => {
    alive.current = false;
  }, []);

  const runInstall = async (target: Extract<UpdateCheck, { kind: "update" }>) => {
    setPhase("installing");
    setInstallError(null);
    setProgress({ ratio: null, downloaded: 0, total: null });
    onStatus(t("正在下载 V{ver}…", { ver: target.latest }));
    try {
      await installPendingUpdate((next) => {
        if (!alive.current) return;
        setProgress(next);
        onStatus(describeProgress(next));
      });
      // installPendingUpdate relaunches the app; nothing after this runs in practice.
    } catch (error) {
      if (!alive.current) return;
      setPhase("settled");
      setProgress(null);
      const message = error instanceof Error ? error.message : t("安装失败");
      setInstallError(t("自动安装失败：{msg}", { msg: message }));
      onStatus(t("自动安装失败，请前往发布页手动下载（{msg}）", { msg: message }));
    }
  };

  const runCheck = async () => {
    if (phase === "checking" || phase === "installing") return;

    // A version the updater plugin already handed us: install it, nothing else to do.
    if (hasPendingInstall()) {
      const known = result ?? cachedUpdateResult();
      if (known?.kind === "update" && known.canInstall) {
        await runInstall(known);
        return;
      }
    }

    // Otherwise ask again. The check retries the in-app updater first, so a version
    // that only the public API knew about still gets a chance to install in place.
    setPhase("checking");
    setInstallError(null);
    onStatus(t("正在检查更新…"));
    const next = await checkForUpdates(version);
    if (!alive.current) return;
    setResult(next);

    if (next.kind === "update" && next.canInstall) {
      await runInstall(next);
      return;
    }

    setPhase("settled");
    if (next.kind === "update") {
      // Still not installable: hand over the installer itself rather than a page to
      // click through, and say why in the tooltip.
      const target = installerUrl(next.latest);
      const opened = await openReleasePage(target);
      onStatus(opened
        ? t("已在浏览器中打开 V{ver} 的安装包下载", { ver: next.latest })
        : t("请手动访问 {url}", { url: target }));
      return;
    }
    onStatus(next.kind === "latest" ? t("检查完成") : next.message);
  };

  const badge =
    phase === "checking"
      ? { text: t("检查中"), tone: "text-[color:var(--tx-2)]" }
      : phase === "installing"
        ? { text: t("安装中"), tone: "text-[color:var(--accent-soft)]" }
        : result?.kind === "update"
          ? { text: t("有新版本"), tone: "text-[color:var(--accent-soft)]" }
          : result?.kind === "latest"
            ? { text: t("已是最新"), tone: "text-[color:var(--ok)]" }
            : result?.kind === "error"
              ? { text: t("检查未通过"), tone: "text-[color:var(--danger)]" }
              : null;

  const actionLabel =
    phase === "checking"
      ? t("检查中…")
      : phase === "installing"
        ? progress?.ratio != null
          ? t("安装中 {percent}%", { percent: Math.round(progress.ratio * 100) })
          : t("安装中…")
        : result?.kind === "update"
          ? result.canInstall
            ? t("更新到 V{ver}", { ver: result.latest })
            : t("下载 V{ver}", { ver: result.latest })
          : result?.kind === "latest"
            ? t("再次检查")
            : result?.kind === "error"
              ? t("重试")
              : t("检查更新");

  const hint =
    phase === "checking"
      ? t("正在连接 GitHub Releases…")
      : phase === "installing"
        ? progress
          ? t("{progress}，完成后自动重启", { progress: describeProgress(progress) })
          : t("正在准备安装…")
        : result?.kind === "update"
          ? result.canInstall
            ? t("一键下载并安装，完成后自动重启")
            : t("自动更新不可用，将改为下载安装包")
          : result?.kind === "latest"
            ? t("当前已是最新版本（V{ver}）", { ver: version })
            : result?.kind === "error"
              ? result.message
              : t("版本信息来自 GitHub Releases");

  return (
    <div className="grid grid-cols-[minmax(0,206px)_minmax(0,1fr)] items-start gap-1.5">
      <div className="flex min-w-0 flex-col gap-1.5">
        <GlassCard className="p-2">
          <div className="flex items-center gap-2">
            {/* The shipped app icon, same art as the header, taskbar and installer: the
                letter tile this used to be looked like a different product next to them. */}
            <img
              src={appIcon}
              alt=""
              draggable={false}
              className="logo-tile h-8 w-8 shrink-0 object-contain"
            />
            <div className="min-w-0">
              <p className="truncate text-[13px] font-extrabold tracking-tight">
                {t("激舞挡板 BeatVisor")}
              </p>
              <p className="mt-0.5 text-[10px] text-[color:var(--tx-3)]">{t("精准遮挡 · 专注视野")}</p>
            </div>
          </div>
          <div className="mt-2">
            <InfoRow label={t("程序名称")}>{t("激舞挡板（BeatVisor）")}</InfoRow>
            <InfoRow label={t("作者")}>Jonlisin（煙嵐）</InfoRow>
            <InfoRow label={t("协作")}>Ella（妙妙）</InfoRow>
            <InfoRow label={t("仓库")}>jonlisin/BeatVisor</InfoRow>
            <InfoRow label={t("开源许可")}>MIT License</InfoRow>
          </div>
        </GlassCard>

        <GlassCard className="p-2">
          <div className="flex items-center justify-between">
            <span className="shell-eyebrow font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("版本信息")}</span>
            {badge && <span className={`text-[10.5px] font-semibold ${badge.tone}`}>{badge.text}</span>}
          </div>
          <div className="mt-1.5">
            <InfoRow label={t("版本号")}>V{version}</InfoRow>
            {/* A version carrying a pre-release suffix (`3.0.0-beta1`) is not a stable
                release, and saying otherwise on the About page misleads the player who
                is asked to report bugs against it. */}
            <InfoRow label={t("版本类型")}>{t(version.includes("-") ? "测试版" : "正式版")}</InfoRow>
            <InfoRow label={t("运行环境")}>Windows 10/11 x64</InfoRow>
          </div>
          {(() => {
            // Highlighted whenever a newer release is known: solid accent instead of glass,
            // plus a pulsing dot so it reads as "something to do here".
            const highlight = result?.kind === "update" || (phase === "idle" && Boolean(notice));
            return (
              <GlassButton
                size="sm"
                material={highlight ? "tinted" : undefined}
                className={`mt-2 w-full ${highlight ? "accent-fill overflow-hidden shadow-[0_4px_16px_rgba(120,103,255,0.45)] hover:brightness-110" : ""}`}
                disabled={phase === "checking" || phase === "installing"}
                title={result?.kind === "update" && !result.canInstall ? lastUpdaterError() ?? undefined : undefined}
                onClick={runCheck}
              >
                <span className="flex items-center justify-center gap-1.5">
                  {highlight && <span aria-hidden="true" className="h-1.5 w-1.5 animate-pulse rounded-full bg-white/90" />}
                  {actionLabel}
                </span>
              </GlassButton>
            );
          })()}
          {phase === "installing" && (
            <div className="mt-1.5 h-[3px] w-full overflow-hidden rounded-full bg-[color:var(--fill-2)]">
              <div
                className="h-full rounded-full bg-[#b6abff] transition-[width] duration-200"
                style={{ width: `${progress?.ratio != null ? Math.round(progress.ratio * 100) : 8}%` }}
              />
            </div>
          )}
          <p className="mt-1.5 line-clamp-2 text-[10.5px] leading-[1.45] text-[color:var(--tx-3)]">{hint}</p>
          {installError && <p className="mt-1 line-clamp-2 text-[10.5px] leading-[1.45] text-[color:var(--danger)]">{installError}</p>}
        </GlassCard>
      </div>

      <div className="flex min-w-0 flex-col gap-1.5">
        <GlassCard className="p-2">
          <span className="shell-eyebrow font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("特别鸣谢")}</span>
          <p className="mt-1 text-[11.5px] leading-[1.6] text-[color:var(--tx-2)]">
            {t("liquid-glass 玻璃组件库（MIT）、Tauri 2 与 WebView2、React 19、Tailwind CSS v4 的开发者与维护者，以及一路试用、反馈问题并提出建议的每一位玩家。")}
          </p>
        </GlassCard>

        <GlassCard className="p-2">
          <span className="shell-eyebrow font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("项目说明与作者声明")}</span>
          <p className="mt-1 text-[11.5px] leading-[1.6] text-[color:var(--tx-2)]">
            <b className="text-[color:var(--tx-hi)]">{t("项目说明：")}</b>
            {t("跟随所选窗口，在左右两侧显示对称挡板，缩短可视键位范围、减少视觉干扰。程序完全本地运行，不读取游戏数据，除检查更新外不产生网络请求。")}
          </p>
          <p className="mt-1.5 text-[11.5px] leading-[1.6] text-[color:var(--tx-2)]">
            <b className="text-[color:var(--tx-hi)]">{t("作者声明：")}</b>
            {t("本程序仅做视野遮挡，不修改游戏文件、不注入游戏进程、不提供任何自动操作或作弊功能，与 Audition 及其发行方无关。软件按「现状」提供，使用风险自负；请勿用于商业倒卖，转载或再分发时请保留原作者与许可信息。")}
          </p>
          <p className="mt-1.5 text-[10.5px] leading-[1.6] text-[color:var(--tx-3)]">
            {t("版本检查只读取 GitHub Releases 的公开版本信息，不上传任何本机数据。")}
          </p>
        </GlassCard>
      </div>
    </div>
  );
}
