import { useCallback, useEffect, useReducer, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import {
  GlassButton,
  GlassTabs,
  GlassCard,
} from "@/components/liquid-glass";
import { GlassSelect } from "@/components/liquid-glass/glass-select";
import { Switch } from "@/components/liquid-glass/controls/Switch";
import { RangeSlider } from "@/components/liquid-glass/controls/RangeSlider";
import { lazy, Suspense } from "react";
import { CompatPanel } from "./components/CompatPanel";
import { AutoBpmPanel } from "./components/AutoBpmPanel";
import { OnboardingWizard } from "./components/OnboardingWizard";
import { ShortcutRecorder } from "./components/ShortcutRecorder";
import { checkForUpdates } from "./update-check";
import { useBeatVisor } from "./useBeatVisor";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauri } from "@/shared/tauri";
import { useStatusText } from "./status-store";
import {
  defaults,
  MASK_WIDTH_MAX,
  type LanguageMode,
  SHORTCUT_ACTIONS,
  SHORTCUT_LABELS,
  GLOBAL_SHORTCUT_ACTIONS,
  applyTheme,
  type Settings,
  type ThemeMode,
} from "@/shared/settings";
import { LOCALES, subscribeLocale, t, type Locale } from "../shared/i18n";
// The header mark is the shipped icon itself, imported straight from the bundle
// source so there is one copy of the artwork in the repository.
import appIcon from "../../src-tauri/icons/128x128.png";

// Both panels are only needed after a click (「关于」标签、新增预设)，先切出来按需加载。
const AboutPanel = lazy(() => import("./components/AboutPanel").then((m) => ({ default: m.AboutPanel })));
const PresetDialog = lazy(() => import("./components/PresetDialog").then((m) => ({ default: m.PresetDialog })));

// Tab labels stay as source strings: they are translated at render time so the
// language picked in Settings applies without rebuilding the module.
const MAIN_TABS = [
  { value: "console", label: "控制台" },
  { value: "appearance", label: "挡板外观" },
  { value: "auto", label: "自动挡屏" },
  { value: "shortcuts", label: "快捷键" },
  { value: "settings", label: "设置" },
  { value: "about", label: "关于" },
] as const;

/** Full names shown in the "following the system" hint. */
const LOCALE_LABELS: Record<Locale, string> = {
  "zh-CN": "简体中文",
  "zh-TW": "繁體中文",
  en: "English",
};

/** Short tag on the language pill: 简 / 繁 / EN / Auto. */
const LOCALE_SHORT: Record<Locale, string> = {
  "zh-CN": "简",
  "zh-TW": "繁",
  en: "EN",
};

/** The theme pill cycles in this order: follow the system → light → dark → back. */
const THEME_CYCLE: ThemeMode[] = ["system", "light", "dark"];

const nextTheme = (mode: ThemeMode): ThemeMode =>
  THEME_CYCLE[(THEME_CYCLE.indexOf(mode) + 1) % THEME_CYCLE.length];

const APPEARANCE_TABS = [
  { value: "size", label: "位置大小" },
  { value: "style", label: "颜色图片" },
  { value: "presets", label: "宽度预设" },
] as const;

export function App() {
  const b = useBeatVisor();
  // Frameless window: the header carries its own controls. `close()` goes through the
  // same close handler the native button used to trigger, so "close to tray" and the
  // cleanup of the child windows still apply.
  const minimiseWindow = useCallback(async () => {
    if (!isTauri) return;
    try {
      await getCurrentWindow().minimize();
    } catch (error: unknown) {
      console.error(t("最小化窗口失败："), error);
    }
  }, []);
  const closeWindow = useCallback(async () => {
    if (!isTauri) return;
    try {
      await getCurrentWindow().close();
    } catch (error: unknown) {
      console.error(t("关闭窗口失败："), error);
    }
  }, []);
  const { settings, actions } = b;
  // Drag the window by its head. The header is the drag surface: a press on a real
  // control (button / menu / input) stays a click and bails before dragging.
  const beginCaptionDrag = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      if (event.button !== 0 || !isTauri) return;
      if (event.target instanceof Element && event.target.closest("button, a, [role='option'], input, select, textarea")) return;
      void getCurrentWindow().startDragging().catch(() => undefined);
    },
    [],
  );
  const fileInputRef = useRef<HTMLInputElement>(null);
  // Set once the launch check finds something newer: drives the red dot on the
  // 关于 tab and the highlight on its install button.
  const [updateNotice, setUpdateNotice] = useState<string | null>(null);
  const [aboutVisited, setAboutVisited] = useState(false);
  // The language pill opens a small menu; the theme pill needs no state (it cycles).
  const [langMenuOpen, setLangMenuOpen] = useState(false);
  const themeName = settings.theme === "system" ? t("跟随系统") : settings.theme === "light" ? t("亮色") : t("暗色");
  const languageShort = settings.language === "system" ? "Auto" : LOCALE_SHORT[settings.language];
  // t() reads the locale at call time; this redraws the shell when it changes.
  const [, redrawForLocale] = useReducer((tick: number) => tick + 1, 0);

  useEffect(() => subscribeLocale(redrawForLocale), []);

  useEffect(() => {
    if (b.activePage === "about") setAboutVisited(true);
  }, [b.activePage]);

  // "Follow the system" has to keep following while the window is open.
  useEffect(() => {
    if (settings.theme !== "system" || typeof window.matchMedia !== "function") return undefined;
    const media = window.matchMedia("(prefers-color-scheme: light)");
    const repaint = () => applyTheme(settings.theme);
    media.addEventListener("change", repaint);
    repaint();
    return () => media.removeEventListener("change", repaint);
  }, [settings.theme]);

  const showUpdateDot = updateNotice !== null && !aboutVisited;
  const tabs = MAIN_TABS.map((tab) =>
    tab.value === "about"
      ? {
          ...tab,
          "aria-label": showUpdateDot ? t("关于（有新版本 V{ver}）", { ver: updateNotice ?? "" }) : undefined,
          label: (
            <span className="relative inline-block">
              {t(tab.label)}
              {showUpdateDot && (
                <span
                  aria-hidden="true"
                  className="absolute -top-[6px] -right-[9px] h-[6px] w-[6px] rounded-full bg-[#ff5a5f] shadow-[0_0_8px_rgba(255,90,95,0.9)] ring-2 ring-[#0d1120]"
                />
              )}
            </span>
          ),
        }
      : { ...tab, label: t(tab.label) },
  );

  const windowOptions = [
    { value: "", label: t("选择游戏窗口…") },
    ...b.targetWindows.map((w) => ({
      value: String(w.handle),
      label: (
        <span className="flex min-w-0 items-baseline gap-1.5">
          <span className="min-w-0 flex-1 truncate">{w.isDefault ? "★ " : ""}{(w.title || t("无标题窗口")).slice(0, 18)}</span>
          <span className="shrink-0 text-[11px] text-[color:var(--tx-3)]">{w.processName || t("未知进程")}</span>
        </span>
      ),
    })),
  ];
  const selectedWindow = b.targetWindows.find((w) => w.selected);

  const resetDefaults = () => {
    actions.update({ width: defaults.width, height: defaults.height, position: defaults.position });
    actions.setStatus(t("已恢复默认设置"));
  };

  // One quiet check per launch: stays silent unless there is something newer to install.
  useEffect(() => {
    let cancelled = false;
    const timer = setTimeout(async () => {
      const result = await checkForUpdates(__APP_VERSION__);
      if (cancelled || result.kind !== "update") return;
      setUpdateNotice(result.latest);
      actions.setStatus(t("发现新版本 V{ver}，可在「关于」页更新", { ver: result.latest }));
    }, 2500);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <main className="app-shell">
      {/* The frameless window is moved by its title bar. The drag region sits on the
          mark, the title block and the empty band between them and the controls — never
          on an element that wraps a button, so a click on minimise / close stays a
          click. */}
      <header
        className="flex items-center gap-3 pb-0 header-drag"
        onPointerDown={beginCaptionDrag}
      >
        {/* The mark is the shipped app icon, not a letter tile: what the user sees
            here matches the taskbar, the tray and the installer. The art carries its
            own silhouette, so it is placed unclipped and unadorned. */}
        <img
          src={appIcon}
          alt=""
          draggable={false}
          className="logo-tile h-10 w-10 shrink-0 object-contain"
        />
        <div>
          <h1 className="text-[16px] font-extrabold tracking-tight">{t("激舞挡板 BeatVisor")}</h1>
          <p className="mt-0.5 text-[12px] text-[color:var(--tx-3)]">{t("精准遮挡 · 专注视野 · 实时跟随")}</p>
        </div>
        {/* Empty band between the title and the controls: the part of the header a
            pointer reaches for when it means to move the window. */}
        <div className="flex-1 self-stretch" aria-hidden="true" />
        <div className="flex shrink-0 flex-col items-end gap-[3px]">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              disabled={b.runningAsAdmin}
              title={b.runningAsAdmin ? t("当前已以管理员身份运行") : t("以管理员身份重新启动后，挡板方可覆盖于游戏窗口之上；游戏内可直接操作，无需切回桌面。")}
              aria-label={b.runningAsAdmin ? t("当前已以管理员身份运行") : t("以管理员身份重新启动")}
              onClick={() => void b.actions.relaunchAsAdmin()}
              className="admin-shield hit-sheen grid h-[22px] w-[22px] shrink-0 place-items-center rounded-full border transition-all duration-200 active:scale-95 disabled:cursor-not-allowed disabled:opacity-45 disabled:active:scale-100 enabled:border-[color:var(--line-2)] enabled:bg-gradient-to-br enabled:from-[#7867ff]/35 enabled:to-[#4fb0ff]/28 enabled:text-[color:var(--tx-hi)] enabled:shadow-[0_2px_10px_rgba(120,103,255,0.25)] enabled:backdrop-blur-md enabled:hover:from-[#7867ff]/55 enabled:hover:to-[#4fb0ff]/42 enabled:hover:text-[color:var(--tx-hi)] enabled:hover:shadow-[0_4px_16px_rgba(120,103,255,0.4)]"
            >
              {/* Microsoft Fluent System Icons — Shield 24 Regular (assets/Shield).
                  The label lives in the tooltip: at 22 px only the shield reads clearly. */}
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" aria-hidden="true" className="shrink-0">
                <path d="M12.01 21.9996C11.94 21.9996 11.86 21.9896 11.79 21.9696C11.43 21.8596 3 19.2396 3 11.9996V5.84957C3 5.45957 3.29 5.13957 3.68 5.09957C3.72 5.09957 7.33 4.71957 11.61 2.10957C11.85 1.95957 12.15 1.95957 12.39 2.10957C16.67 4.72957 20.28 5.09957 20.32 5.09957C20.7 5.13957 21 5.45957 21 5.84957V11.9996C21 19.2396 12.58 21.8596 12.22 21.9696C12.15 21.9896 12.08 21.9996 12 21.9996H12.01ZM4.51 6.49957V11.9996C4.51 17.5296 10.76 20.0196 12.01 20.4596C13.26 20.0196 19.51 17.5296 19.51 11.9996V6.49957C18.24 6.27957 15.36 5.58957 12.01 3.62957C8.66 5.59957 5.77 6.27957 4.51 6.49957Z" fill="currentColor" opacity="0.95" />
              </svg>
            </button>
            {/* A frameless window owns its close and minimise buttons. The title bar is
                fixed-size, so there is no maximise: the pair mirrors a native frame. */}
            <div className="flex items-center gap-[2px]" role="group" aria-label={t("窗口控制")}>
              <button type="button" className="win-btn" title={t("最小化")} aria-label={t("最小化")} onClick={() => void minimiseWindow()}>
                <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
                  <path d="M2.2 5h5.6" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
                </svg>
              </button>
              <button type="button" className="win-btn win-btn-close" title={t("关闭")} aria-label={t("关闭")} onClick={() => void closeWindow()}>
                <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
                  <path d="M2.6 2.6l4.8 4.8M7.4 2.6L2.6 7.4" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
                </svg>
              </button>
            </div>
          </div>
          {/* Theme, language and the guide sit in one row under the elevation pill:
              the two settings that used to live on the Settings page are one click
              away from every page now. */}
          <div className="flex items-center gap-1">
            <button
              type="button"
              onClick={() => actions.update({ theme: nextTheme(settings.theme) })}
              title={`${t("主题")}：${themeName}（${t("点击切换")}）`}
              aria-label={`${t("主题")}：${themeName}`}
              className="hit-glass grid h-[18px] w-[28px] shrink-0 place-items-center rounded-full text-[color:var(--tx-2)] hover:text-[color:var(--tx-hi)]"
            >
              {settings.theme === "system" ? (
                <span className="text-[11px] font-bold leading-none">A</span>
              ) : settings.theme === "light" ? (
                <svg width="10" height="10" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                  <circle cx="12" cy="12" r="4" stroke="currentColor" strokeWidth="1.9" />
                  <path d="M12 2.4v2.4M12 19.2v2.4M2.4 12h2.4M19.2 12h2.4M5.3 5.3l1.7 1.7M17 17l1.7 1.7M18.7 5.3L17 7M7 17l-1.7 1.7" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" />
                </svg>
              ) : (
                <svg width="10" height="10" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                  <path d="M20.3 14.2A8.5 8.5 0 1 1 9.8 3.7a6.8 6.8 0 0 0 10.5 10.5Z" stroke="currentColor" strokeWidth="1.9" strokeLinejoin="round" />
                </svg>
              )}
            </button>
            {/* flex, not inline-flex: an inline box added half a pixel of line-height
                and pushed this pill off the baseline of the two beside it. */}
            <div className="relative flex items-center">
              <button
                type="button"
                onClick={() => setLangMenuOpen((open) => !open)}
                aria-haspopup="listbox"
                aria-expanded={langMenuOpen}
                title={`${t("语言")}：${settings.language === "system" ? t("跟随系统") : LOCALE_LABELS[settings.language]}`}
                className={`hit-glass flex h-[18px] items-center gap-[3px] rounded-full px-[7px] text-[11px] leading-none font-semibold ${
                  langMenuOpen ? "text-[color:var(--tx-hi)]" : "text-[color:var(--tx-2)] hover:text-[color:var(--tx-hi)]"
                }`}
              >
                {languageShort}
                <svg width="6" height="6" viewBox="0 0 10 10" fill="none" aria-hidden="true" className={langMenuOpen ? "rotate-180 transition-transform" : "transition-transform"}>
                  <path d="M2 3.6 5 6.6l3-3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
              </button>
              {langMenuOpen && (
                <>
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-hidden="true"
                    onClick={() => setLangMenuOpen(false)}
                    className="fixed inset-0 z-40 cursor-default"
                  />
                  <div
                    role="listbox"
                    aria-label={t("语言")}
                    className="hit-glass absolute top-[21px] right-0 z-50 w-[124px] rounded-[10px] p-1 shadow-[0_12px_28px_rgba(0,0,0,0.38)]"
                  >
                    {([{ value: "system" as LanguageMode, label: t("跟随系统"), short: "Auto" }].concat(
                      LOCALES.map((entry) => ({ value: entry.id as LanguageMode, label: t(LOCALE_LABELS[entry.id]), short: LOCALE_SHORT[entry.id] })),
                    )).map((option) => (
                      <button
                        key={option.value}
                        type="button"
                        role="option"
                        aria-selected={settings.language === option.value}
                        onClick={() => { actions.setLanguage(option.value); setLangMenuOpen(false); }}
                        className={`${settings.language === option.value ? "accent-fill hit-sheen" : "hit-sheen text-[color:var(--tx-1)] hover:text-[color:var(--tx-hi)]"} flex w-full items-center justify-between gap-2 rounded-md px-[6px] py-[4px] text-[11px]`}
                      >
                        <span className="truncate">{option.label}</span>
                        <span className="shrink-0 text-[9px] opacity-70">{option.short}</span>
                      </button>
                    ))}
                  </div>
                </>
              )}
            </div>
          <button
            type="button"
            onClick={() => actions.update({ onboardingDone: false })}
            title={t("重新查看新手引导：功能概览、管理员权限、选择窗口、悬浮条与托盘、快捷键与配置")}
            aria-label={t("重新查看新手引导")}
            className="hit-glass group inline-flex h-[18px] items-center gap-1.5 rounded-full pl-1.5 pr-2.5 text-[11px] leading-none font-medium text-[color:var(--tx-2)] hover:text-[color:var(--tx-hi)]"
          >
            <svg width="9" height="9" viewBox="0 0 16 16" fill="none" aria-hidden="true" className="shrink-0 opacity-80 transition-opacity group-hover:opacity-100">
              <circle cx="8" cy="8" r="6.4" stroke="currentColor" strokeWidth="1.4" />
              <path d="M6.35 6.15a1.7 1.7 0 1 1 2.4 1.72c-.5.22-.75.62-.75 1.13v.2" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
              <circle cx="8" cy="11.5" r="0.85" fill="currentColor" />
            </svg>
            {t("新手引导")}
          </button>
          </div>
        </div>
      </header>

      <GlassTabs
        aria-label={t("主导航")}
        options={tabs}
        value={b.activePage}
        onValueChange={b.setActivePage}
        size="sm"
        className="self-start"
      />

      {/* The BPM page owns the full width: its capture region and the width curve
          need the room, and the shade preview it would otherwise share is already
          represented by the curve and the live readout. */}
      <div className={b.activePage === "about" || b.activePage === "auto" ? "workspace workspace-wide" : "workspace"}>
        <section className="primary-column">
          {b.activePage === "console" && (
            <>
              <GlassCard className="p-3.5">
                <span className="shell-eyebrow block font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("跟随对象")}</span>
                <div className="mt-1">
                  <GlassSelect
                    aria-label={t("选择游戏窗口")}
                    label={t("游戏窗口")}
                    options={windowOptions}
                    value={selectedWindow ? String(selectedWindow.handle) : ""}
                    onValueChange={(next) => void actions.selectTargetWindow(next ? Number(next) : null)}
                    placeholder={t("选择游戏窗口…")}
                  />
                </div>
                <div className="mt-3 flex gap-2">
                  <GlassButton size="sm" className="h-8 flex-1 btn-label" onClick={actions.pickWindow}>{t("点选窗口")}</GlassButton>
                  <GlassButton size="sm" className="h-8 flex-1 btn-label" onClick={() => void actions.refreshTargetWindows()}>{t("刷新")}</GlassButton>
                </div>
                <p className="shell-hint hint-pair">
                  <span>{t("优先识别 audition.exe 与 BeatWorld.exe")}</span>
                  <span>{t("也可直接点选运行中的窗口")}</span>
                </p>
              </GlassCard>

              <GlassCard className="p-3.5">
                <span className="shell-eyebrow font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("常用操作")}</span>
                <div className="mt-3 grid grid-cols-2 gap-2">
                  <GlassButton material="tinted" size="sm" className="accent-fill h-8 overflow-hidden btn-label" onClick={() => void actions.setOverlayVisible(true)}>{t("显示挡板")}</GlassButton>
                  <GlassButton size="sm" className="h-8 btn-label" onClick={() => void actions.setOverlayVisible(false)}>{t("隐藏挡板")}</GlassButton>
                  <GlassButton size="sm" className="h-8 btn-label" onClick={() => actions.applyAction("toggle-mini-toolbar")}>{t("悬浮条(F12)")}</GlassButton>
                  <GlassButton size="sm" className="h-8 btn-label" onClick={resetDefaults}>{t("恢复默认")}</GlassButton>
                </div>
                <p className="shell-hint">{t("恢复默认只重置宽度、高度与垂直位置。")}</p>
              </GlassCard>
            </>
          )}

          {b.activePage === "appearance" && (
            <GlassCard className="p-3.5">
              <GlassTabs
                aria-label={t("挡板外观分类")}
                options={APPEARANCE_TABS.map((tab) => ({ ...tab, label: t(tab.label) }))}
                value={b.activeSub}
                onValueChange={b.setActiveSub}
                size="xs"
                className="mb-3 w-full"
                itemClassName="flex-1"
              />

              {b.activeSub === "size" && (
                <div className="flex flex-col gap-3">
                  <RangeSlider
                    size="sm"
                    label={t("挡板垂直位置")}
                    value={settings.position}
                    min={65}
                    max={75}
                    step={0.1}
                    onChange={(v) => actions.update({ position: v })}
                    showValue
                  />
                  <RangeSlider
                    size="sm"
                    label={t("挡板高度")}
                    value={settings.height}
                    min={150}
                    max={250}
                    step={1}
                    onChange={(v) => actions.update({ height: v })}
                    showValue
                  />
                  <RangeSlider
                    size="sm"
                    label={t("挡板宽度（左右对称）")}
                    value={settings.width}
                    min={20}
                    max={MASK_WIDTH_MAX}
                    step={1}
                    onChange={(v) => { actions.update({ width: v }, false); actions.schedulePersist(); actions.showRulerTemporarily(); }}
                    showValue
                  />
                  <p className="shell-hint">{t("宽度可在右侧预览下方调节，左右两侧始终保持对称。")}</p>
                </div>
              )}

              {b.activeSub === "style" && (
                <div className="flex flex-col gap-2">
                  <RangeSlider
                    size="sm"
                    label={t("挡板不透明度")}
                    value={settings.opacity}
                    min={20}
                    max={100}
                    step={1}
                    onChange={(v) => actions.update({ opacity: v })}
                    showValue
                  />
                  <div className="flex items-center justify-between">
                    <span className="text-xs text-[color:var(--tx-1)]">{t("挡板颜色")}</span>
                    <label className="cursor-pointer" aria-label={t("选择挡板颜色")}>
                      <input
                        type="color"
                        aria-label={t("选择挡板颜色")}
                        value={settings.color}
                        onChange={(e) => actions.update({ color: e.target.value })}
                        className="color-well h-8 w-16 cursor-pointer bg-transparent"
                      />
                    </label>
                  </div>
                  <Switch
                    label={t("纯色挡板")}
                    description={t("移除水印、纹理与高光，呈现单色，默认黑色")}
                    checked={settings.solidColor}
                    onChange={(checked) => actions.update({ solidColor: checked })}
                  />
                  <Switch
                    label={t("显示宽度刻度")}
                    description={t("选中挡板或调整宽度时，显示 300 px 刻度作为参照")}
                    checked={settings.showRuler}
                    onChange={(checked) => actions.update({ showRuler: checked })}
                  />
                  <div className="flex flex-col gap-1.5">
                    <span className="text-xs text-[color:var(--tx-1)]">{t("背景图片")}</span>
                    <div className="flex items-center gap-2">
                      <input
                        ref={fileInputRef}
                        type="file"
                        accept="image/png,image/svg+xml,image/jpeg,image/webp,image/gif,image/bmp"
                        className="hidden"
                        onChange={(e) => {
                          const file = e.target.files?.[0];
                          if (!file) return;
                          if (file.size > 1_500_000) { actions.setStatus(t("图片超过 1.5 MB，请选择较小的文件")); e.target.value = ""; return; }
                          const reader = new FileReader();
                          reader.onload = () => {
                            if (typeof reader.result === "string") actions.update({ image: reader.result });
                          };
                          reader.readAsDataURL(file);
                          e.target.value = "";
                        }}
                      />
                      <GlassButton
                        size="sm"
                        title={t("背景图片（PNG、SVG、JPEG、WebP、GIF、BMP）")}
                        onClick={() => fileInputRef.current?.click()}
                      >
                        {t("选择图片")}
                      </GlassButton>
                      <span className="min-w-0 flex-1 truncate text-[11px] text-[color:var(--tx-2)]">
                        {settings.image ? t("已选择图片") : t("尚未选择")}
                      </span>
                      {settings.image && (
                        <GlassButton size="sm" onClick={() => actions.update({ image: null })}>{t("移除")}</GlassButton>
                      )}
                    </div>
                  </div>
                </div>
              )}

              {b.activeSub === "presets" && (
                <PresetPanel b={b} onAdd={() => actions.openPresetEditor()} />
              )}
            </GlassCard>
          )}

          {b.activePage === "auto" && (
            <AutoBpmPanel
              currentWidth={settings.width}
              bpmPresets={settings.presets.filter((preset) => preset.bpm !== null).length}
              mode={settings.autoPanelMode}
              onModeChange={(mode) => actions.update({ autoPanelMode: mode })}
              onStatus={actions.setStatus}
              onImportDefaults={(rows) => actions.importDefaultPresets(rows)}
            />
          )}

          {b.activePage === "shortcuts" && (
            <GlassCard className="p-3.5">
              <div className="mb-2 flex items-baseline gap-3">
                <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("键盘操作")}</span>
                <h2 className="shrink-0 text-[13px] font-bold">{t("快捷键")}</h2>
              </div>
              <div className="flex flex-col">
                {SHORTCUT_ACTIONS.map((action) => (
                  <ShortcutRecorder
                    key={action}
                    label={t(SHORTCUT_LABELS[action])}
                    binding={settings.shortcuts[action]}
                    scope={GLOBAL_SHORTCUT_ACTIONS.includes(action) ? t("全局") : t("前台")}
                    onCapture={(binding) => actions.setShortcut(action, binding)}
                  />
                ))}
                <ShortcutRow label={t("选中挡板后调整宽度")} keys="↑ / → / ↓ / ←" />
              </div>
              <div className="mt-1.5 border-t border-[color:var(--line-1)] pt-1.5">
                <Switch
                  label={t("启用快捷键")}
                  description={t("关闭后全部快捷键失效")}
                  checked={settings.shortcutsEnabled}
                  onChange={(checked) => actions.update({ shortcutsEnabled: checked })}
                />
                {/* One flowing paragraph, not two stacked blocks: each fact was a single
                    short line, so stacking them left the right half of the card empty.
                    `shell-hint-flush` turns off the balancing used elsewhere, which would
                    otherwise keep splitting these into two half-width lines. */}
                <p className="shell-hint shell-hint-flush">
                  {t("点击按键框后按新组合键；四个方向键固定用于调整挡板宽度。")}{" "}
                  {t("F3、F4、F5、Esc、Ctrl+N 与 F12 在游戏窗口下同样可用。")}
                </p>
              </div>
            </GlassCard>
          )}

          {b.activePage === "settings" && (
            <>
            {/* Language and theme now live in the header, so the switches spread over the
                column instead of leaving a gap at the bottom. */}
            <GlassCard className="flex flex-1 flex-col p-3">
              <div className="flex items-baseline gap-3">
                <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("使用偏好")}</span>
                <h2 className="shrink-0 text-[13px] font-bold">{t("设置")}</h2>
              </div>
              {/* Five switches share the fixed-height frame with the preview beside them,
                  so they sit closer together rather than pushing the status line out. */}
              <div className="mt-1.5 flex flex-1 flex-col justify-between gap-1">
                <Switch
                  label={t("锁定位置")}
                  description={t("挡板不可拖动、不可微调")}
                  checked={settings.locked}
                  onChange={(checked) => actions.update({ locked: checked })}
                />
                <Switch
                  label={t("关闭按钮收至托盘")}
                  description={t("关闭仅隐藏，托盘继续工作")}
                  checked={settings.closeBehavior === "tray"}
                  onChange={(checked) => actions.update({ closeBehavior: checked ? "tray" : "quit" })}
                />
                <Switch
                  label={t("启动时显示悬浮条")}
                  description={t("随程序启动一同显示")}
                  checked={settings.miniToolbarAutoShowOnLaunch}
                  onChange={(checked) => actions.update({ miniToolbarAutoShowOnLaunch: checked })}
                />
                <Switch
                  label={t("最小化时显示悬浮条")}
                  description={t("最小化主窗口时自动显示")}
                  checked={settings.miniToolbarAutoShowOnMinimize}
                  onChange={(checked) => actions.update({ miniToolbarAutoShowOnMinimize: checked })}
                />
                <Switch
                  label={t("悬浮条自动闲置")}
                  description={t("静止 5 秒后自动淡化")}
                  checked={settings.miniToolbarIdleTimeout}
                  onChange={(checked) => actions.update({ miniToolbarIdleTimeout: checked })}
                />
              </div>
            </GlassCard>

            <GlassCard className="p-3">
              <div className="flex items-baseline gap-3">
                <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("配置文件")}</span>
                <h2 className="shrink-0 text-[13px] font-bold">{t("导入 / 导出")}</h2>
              </div>
              <div className="mt-2 flex gap-2">
                <GlassButton size="sm" className="h-8 flex-1 btn-label" onClick={() => void actions.exportSettings()}>{t("导出配置")}</GlassButton>
                <GlassButton size="sm" className="h-8 flex-1 btn-label" onClick={() => void actions.importSettings()}>{t("导入配置")}</GlassButton>
              </div>
              <p className="shell-hint">{t("导出 JSON 可换机迁移；导入会覆盖并自动备份。")}</p>
            </GlassCard>
            </>
          )}

          {b.activePage === "about" && (
            <Suspense fallback={null}>
              <AboutPanel version={__APP_VERSION__} notice={updateNotice} onStatus={actions.setStatus} />
            </Suspense>
          )}

          <StatusLine />
        </section>

        <aside className="side-column">
          <GlassCard className="p-3">
            <div className="flex items-baseline justify-between">
              <span className="text-[13px] font-bold">{t("挡板预览")}</span>
              <span className={`text-[11px] ${b.overlayVisible ? "text-[color:var(--ok)]" : "text-[color:var(--tx-3)]"}`}>
                {b.overlayVisible ? t("实时") : t("已隐藏")}
              </span>
            </div>
            <div className="mt-1.5">
              <PreviewScreen settings={settings} />
            </div>
            <div className="mt-2 border-t border-[color:var(--line-1)] pt-1.5">
              <RangeSlider
                size="sm"
                label={t("挡板宽度")}
                value={settings.width}
                min={20}
                max={MASK_WIDTH_MAX}
                step={1}
                onChange={(v) => { actions.update({ width: v }, false); actions.schedulePersist(); actions.showRulerTemporarily(); }}
                showValue
              />
              <RangeSlider
                size="sm"
                label={t("挡板不透明度")}
                value={settings.opacity}
                min={20}
                max={100}
                step={1}
                onChange={(v) => actions.update({ opacity: v })}
                showValue
              />
            </div>
          </GlassCard>

          <GlassCard className="p-3.5">
            <CompatPanel
              report={b.compat}
              running={b.compatRunning}
              onRun={() => void actions.runCompatCheck()}
            />
          </GlassCard>
        </aside>
      </div>

      <footer className="flex items-center justify-between gap-2 border-t border-[color:var(--line-1)] pt-1.5 text-[11px] text-[color:var(--tx-3)]">
        <span className="shrink-0">V{__APP_VERSION__} · Designed by Jonlisin(煙嵐)</span>
        <span className="shrink-0">{t("设置仅保存在本机")}</span>
      </footer>

      <OnboardingWizard
        open={!settings.onboardingDone}
        runningAsAdmin={b.runningAsAdmin}
        onSelectWindow={() => actions.pickWindow()}
        onRelaunchAsAdmin={() => void actions.relaunchAsAdmin()}
        onFinish={() => actions.update({ onboardingDone: true })}
      />

      <Suspense fallback={null}>
        <PresetDialog
          open={b.presetDialogOpen}
          onOpenChange={actions.setPresetDialogOpen}
          presets={settings.presets}
          currentWidth={settings.width}
          onSubmit={(bpm, width, index) => actions.addOrUpdatePreset(bpm, width, index)}
        />
      </Suspense>
    </main>
  );
}

// Only this line re-renders when the status text changes.
function StatusLine() {
  const status = useStatusText();
  return (
    <p className="mt-auto pt-1 text-[12px] text-[color:var(--tx-2)]" role="status">
      {t(status)}
    </p>
  );
}


function ShortcutRow({ label, keys }: { label: string; keys: string }) {
  return (
    <div className="flex min-h-[18px] items-center justify-between border-b border-[color:var(--line-1)] py-[3px]">
      <span className="min-w-0 flex-1 truncate text-[12px] text-[color:var(--tx-1)]">{label}</span>
      <kbd className="rounded-md border border-[color:var(--line-2)] bg-[color:var(--fill-2)] px-2 py-0.5 text-[11px] font-semibold text-[color:var(--accent-soft)]">{keys}</kbd>
    </div>
  );
}

function PreviewScreen({ settings }: { settings: Settings }) {
  // Same CSS variables / classes the real overlay window applies; the masks below
  // render with the actual `.shade-mask` styles, preview-scaled.
  const vars = {
    "--mask-position": `${settings.position}%`,
    "--mask-height": `${Math.max(18, settings.height / 3)}px`,
    "--mask-width": `${settings.width / 3}px`,
    "--mask-opacity-percent": `${settings.opacity}%`,
    "--mask-color": settings.color,
    "--mask-image": settings.image ? `url("${settings.image}")` : undefined,
  } as CSSProperties;
  const cls = [
    "pv-screen",
    settings.image ? "mask-has-image" : "",
    settings.solidColor ? "mask-solid-color" : "",
  ].join(" ");
  return (
    <div className={cls} style={vars}>
      <div className="absolute inset-0 z-10 flex flex-col items-center justify-center gap-1 text-[color:var(--tx-2)]">
        <span className="text-[color:var(--tx-hi)]">{t("专注打激舞")}</span>
        <span className="text-[12px]">{t("清晰视野，不受干扰")}</span>
      </div>
      <div className="shade-mask shade-mask-left">
        <span className="shade-track" /><span className="shade-track" /><span className="shade-track" />
      </div>
      <div className="shade-mask shade-mask-right">
        <span className="shade-track" /><span className="shade-track" /><span className="shade-track" />
      </div>
    </div>
  );
}

function PresetPanel({ b, onAdd }: { b: ReturnType<typeof useBeatVisor>; onAdd: () => void }) {
  const { settings, actions } = b;
  const visible = b.presetsExpanded ? settings.presets : settings.presets.slice(0, 9);
  // Local text drafts for each width input, so typing an intermediate value
  // like "190" or "182" is not clamped to 20 while still being entered.
  const [drafts, setDrafts] = useState<Record<number, string>>({});

  const draftWidth = (index: number, presetWidth: number) =>
    drafts[index] ?? String(presetWidth);

  const commitWidth = (index: number) => {
    const parsed = Number(drafts[index]);
    actions.updatePresetWidth(index, Number.isFinite(parsed) ? parsed : settings.presets[index].width);
    setDrafts((prev) => {
      const next = { ...prev };
      delete next[index];
      return next;
    });
  };

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between">
        <span className="text-sm text-[color:var(--tx-1)]">{t("宽度预设")}</span>
        <GlassButton size="sm" onClick={onAdd}>{t("＋ 添加")}</GlassButton>
      </div>
      <div className="grid grid-cols-3 gap-1.5">
        {visible.map((preset, index) => (
          <button
            key={index}
            type="button"
            className="hit-glass flex h-8 min-w-0 flex-col items-center justify-center rounded-xl px-0.5 text-[10px] text-[color:var(--tx-1)]"
            onClick={() => { actions.update({ width: preset.width }); actions.showRulerTemporarily(); }}
          >
            <span className="max-w-full truncate leading-tight">{t(preset.name || "预设")}</span>
            <small className="text-[8px] leading-tight text-[color:var(--accent-soft)]">{preset.width}px</small>
          </button>
        ))}
      </div>
      {settings.presets.length > 9 && (
        <GlassButton size="sm" onClick={() => b.setPresetsExpanded(!b.presetsExpanded)}>
          {b.presetsExpanded ? t("收起") : t("展开（{n} 个）", { n: settings.presets.length })}
        </GlassButton>
      )}
      <details className="rounded-xl p-0">
        <summary className="hit-glass cursor-pointer rounded-lg px-2 py-1 text-[13px] text-[color:var(--tx-2)] hover:text-[color:var(--tx-hi)]">{t("编辑预设 BPM 与宽度")}</summary>
        <div className="mt-2 flex flex-col gap-1.5">
          {settings.presets.map((preset, index) => (
            <div key={preset.name + index} className="flex items-center gap-1.5">
              <input
                type="number"
                aria-label={t("BPM 数值（60–220）")}
                min={60}
                max={220}
                step={1}
                inputMode="numeric"
                value={preset.bpm ?? ""}
                placeholder="BPM"
                onChange={(e) => actions.updatePresetBpm(index, e.target.value)}
                className="preset-width-input h-8 w-[62px] min-w-0 rounded-lg bg-[color:var(--fill-2)] px-1.5 text-[12px] text-[color:var(--tx-hi)] outline-none"
              />
              <span className="min-w-0 flex-1 truncate text-[12px] text-[color:var(--tx-2)]">
                {preset.bpm === null ? t("未绑定 BPM，不参与自动挡屏") : `${preset.name}`}
              </span>
              <input
                type="number"
                min={20}
                max={MASK_WIDTH_MAX}
                step={1}
                value={draftWidth(index, preset.width)}
                onChange={(e) => setDrafts((prev) => ({ ...prev, [index]: e.target.value }))}
                onBlur={() => commitWidth(index)}
                onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }}
                onFocus={(e) => e.target.select()}
                className="preset-width-input h-8 w-[58px] min-w-0 rounded-lg bg-[color:var(--fill-2)] px-1.5 text-[12px] text-[color:var(--tx-hi)] outline-none"
              />
              <GlassButton
                size="sm"
                aria-label={t("删除预设")}
                className="h-8 w-8 shrink-0 rounded-lg px-0 text-[13px]"
                onClick={() => actions.deletePreset(index)}
              >
                ✕
              </GlassButton>
            </div>
          ))}
        </div>
      </details>
      <p className="text-[11px] text-[color:var(--tx-3)]">{t("默认包含一个 200 px 示例，可自行添加预设；宽度范围 20–500 px。")}</p>
    </div>
  );
}
