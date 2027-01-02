// "BPM 自动" panel: locate where the game prints the tempo, watch the reading,
// and steer the width model with anchors and learned samples.
//
// The window is a fixed 552 px tall frame with no page scrolling, so the three
// sections are laid out as one full-width card plus a two-column pair below it.

import { useCallback, useEffect, useRef, useState } from "react";
import { GlassButton, GlassCard, GlassTabs } from "@/components/liquid-glass";
import { Switch } from "@/components/liquid-glass/controls/Switch";
import { isTauri, invokeTauri, listenTauri, commands, events } from "@/shared/tauri";
import type { AutoPanelMode } from "@/shared/settings";
import {
  BPM_MIN,
  BPM_MAX,
  WIDTH_MIN,
  WIDTH_MAX,
  clockText,
  curvePoints,
  paintPreview,
  samplePoint,
  PRESETS_NEEDED,
  type AutoReading,
  type AutoSnapshot,
  type CursorAndScreen,
  type DefaultEntry,
  type PreviewResult,
  type Scene,
} from "@/shared/auto-bpm";
import { t } from "../../shared/i18n";

const FIELD =
  "h-[26px] w-full min-w-0 rounded-full bg-[color:var(--fill-1)] px-2.5 text-[11px] tabular-nums text-[color:var(--tx-hi)] outline-none ring-1 ring-white/10 ring-inset focus:ring-[#7867ff]/60";

const CHIP =
  "rounded-full px-1.5 py-0.5 text-[10px] leading-none tabular-nums";

type Props = {
  currentWidth: number;
  /** How many presets name a tempo; the reader stays off below {@link PRESETS_NEEDED}. */
  bpmPresets: number;
  /** Novice shows the reading and the width it holds; master shows the tuning tools too. */
  mode: AutoPanelMode;
  onModeChange: (mode: AutoPanelMode) => void;
  onStatus: (text: string) => void;
  /** Writes the rows into the toolbar as ordinary presets; returns how many were added. */
  onImportDefaults: (rows: DefaultEntry[]) => number;
};

/** A table row being typed, kept as text so a half-typed number is not thrown away. */
type DraftRow = { bpm: string; width: string };

const asDraft = (rows: DefaultEntry[]): DraftRow[] =>
  rows.map((row) => ({ bpm: String(row.bpm), width: String(row.width) }));

export function AutoBpmPanel({ currentWidth, bpmPresets, mode, onModeChange, onStatus, onImportDefaults }: Props) {
  const [snapshot, setSnapshot] = useState<AutoSnapshot | null>(null);
  const [slot, setSlot] = useState(0);
  const [preview, setPreview] = useState<PreviewResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [anchorBpm, setAnchorBpm] = useState("");
  const [anchorWidth, setAnchorWidth] = useState("");
  // The shipped table, open in its editor as typed text.
  const [draft, setDraft] = useState<DraftRow[] | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const adopt = useCallback((next: AutoSnapshot) => {
    setSnapshot(next);
    setSlot((current) => (next.regions.some((region) => region.slot === current) ? current : next.regions[0]?.slot ?? 0));
  }, []);

  const reload = useCallback(async () => {
    if (!isTauri) return;
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoSnapshot));
    } catch (error) {
      onStatus(t("读取 BPM 设置失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, onStatus]);

  useEffect(() => {
    void reload();
    if (!isTauri) return undefined;
    const stops: Array<() => void> = [];
    void listenTauri<AutoReading>(events.autoBpm, (reading) => {
      setSnapshot((previous) => (previous ? { ...previous, bpm: reading.bpm, width: reading.width } : previous));
    }).then((stop) => stops.push(stop));
    void listenTauri<{ message: string }>(events.autoBpmError, (payload) => {
      setSnapshot((previous) => (previous ? { ...previous, lastError: payload.message } : previous));
    }).then((stop) => stops.push(stop));
    void listenTauri<{ enabled: boolean }>(events.autoEnabled, () => {
      void reload();
    }).then((stop) => stops.push(stop));
    void listenTauri<unknown>(events.autoLearned, () => {
      void reload();
    }).then((stop) => stops.push(stop));
    void listenTauri<unknown>(events.autoCalibrated, () => {
      void reload();
    }).then((stop) => stops.push(stop));
    void listenTauri<{ armed: number | null; scene: Scene; clock?: number | null }>(
      events.autoArmed,
      (payload) => {
        setSnapshot((previous) =>
          previous
            ? {
                ...previous,
                armed: payload.armed,
                scene: payload.scene,
                ...(payload.clock === undefined ? {} : { clock: payload.clock }),
              }
            : previous,
        );
      },
    ).then((stop) => stops.push(stop));
    return () => {
      stops.forEach((stop) => stop());
    };
  }, [reload]);

  // Paint the last preview once React has the canvas on screen.
  useEffect(() => {
    if (preview && canvasRef.current) paintPreview(canvasRef.current, preview);
  }, [preview]);

  /** Why the switch refuses to close, kept in one place so the toast and the line agree. */
  const defaults = snapshot?.defaults ?? [];
  const defaultsOn = snapshot ? snapshot.defaultsEnabled : true;
  // Two rows already cover every tempo between them, so the table can stand in for a
  // thick preset list — that is what makes the reader usable on a fresh install.
  const defaultsUsable = defaultsOn && defaults.length >= 2;
  const presetsHint = t("自定义预设数量设置越多，密度越高，自动挡屏越精准")
    + t("（当前 {n}/{need} 个曲速预设）", { n: bpmPresets, need: PRESETS_NEEDED });
  const tooFewPresets = bpmPresets < PRESETS_NEEDED && !defaultsUsable;

  const toggle = useCallback(async (enabled: boolean) => {
    // A table this thin would leave most songs to the curve, so switching on is
    // refused here as well as in the backend — the reason is the same either way.
    if (enabled && tooFewPresets) {
      onStatus(presetsHint);
      return;
    }
    setBusy(true);
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoSetEnabled, { enabled }));
      onStatus(enabled ? t("已开启 BPM 自动挡屏") : t("已关闭 BPM 自动挡屏"));
    } catch (error) {
      onStatus(
        String(error).includes("need-presets")
          ? presetsHint
          : t("切换 BPM 自动挡屏失败：{msg}", { msg: String(error) }),
      );
    } finally {
      setBusy(false);
    }
  }, [adopt, onStatus, tooFewPresets, presetsHint]);

  /** Scan the game picture once and adopt every tempo box it finds. */
  const calibrate = useCallback(async () => {
    setBusy(true);
    onStatus(t("正在自动定位 BPM 显示位置…"));
    try {
      const next = await invokeTauri<AutoSnapshot>(commands.autoCalibrate);
      adopt(next);
      onStatus(t("自动定位完成：已找到 {n} 处 BPM 显示位置", { n: next.regions.length }));
    } catch (error) {
      onStatus(t("自动定位未成功：{msg}", { msg: String(error) }));
    } finally {
      setBusy(false);
    }
  }, [adopt, onStatus]);

  /** Fallback for unusual layouts: take the cursor as the box's top-left corner. */
  const pickCorner = useCallback(async () => {
    try {
      const cursor = await invokeTauri<CursorAndScreen>(commands.autoCursorAndScreen);
      adopt(await invokeTauri<AutoSnapshot>(commands.autoSetRegion, {
        slot,
        left: Math.round(cursor.x),
        top: Math.round(cursor.y),
        width: 240,
        height: 48,
      }));
      onStatus(
        cursor.relative
          ? t("已把光标位置（相对游戏窗口）{x}, {y} 作为位置 {n} 的左上角", { x: cursor.x, y: cursor.y, n: slot + 1 })
          : t("已把光标位置 {x}, {y} 作为位置 {n} 的左上角", { x: cursor.x, y: cursor.y, n: slot + 1 }),
      );
    } catch (error) {
      onStatus(t("读取光标位置失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, onStatus, slot]);

  const runPreview = useCallback(async () => {
    setBusy(true);
    try {
      const result = await invokeTauri<PreviewResult>(commands.autoPreview, { slot });
      setPreview(result);
      if (result.bpm) {
        onStatus(t("识别到 BPM {bpm}，对应宽度 {width} px", { bpm: result.bpm, width: result.shade ?? currentWidth }));
      }
      // A miss is already spelled out under the reading, so it must not be
      // repeated verbatim on the status line as well.
    } catch (error) {
      onStatus(t("预览失败：{msg}", { msg: String(error) }));
    } finally {
      setBusy(false);
    }
  }, [currentWidth, onStatus, slot]);

  const addAnchor = useCallback(async () => {
    const bpm = Number(anchorBpm);
    const width = Number(anchorWidth || currentWidth);
    if (!Number.isFinite(bpm) || bpm < BPM_MIN || bpm > BPM_MAX) {
      onStatus(t("锚点 BPM 需在 {min}–{max} 之间", { min: BPM_MIN, max: BPM_MAX }));
      return;
    }
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoAddAnchor, { bpm: Math.round(bpm), width: Math.round(width) }));
      setAnchorBpm("");
      setAnchorWidth("");
      onStatus(t("已添加锚点：{bpm} BPM → {width} px", { bpm: Math.round(bpm), width: Math.round(width) }));
    } catch (error) {
      onStatus(t("添加锚点失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, anchorBpm, anchorWidth, currentWidth, onStatus]);

  const removeAnchor = useCallback(async (bpm: number) => {
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoRemoveAnchor, { bpm }));
    } catch (error) {
      onStatus(t("移除锚点失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, onStatus]);

  const deleteSample = useCallback(async (index: number) => {
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoDeleteSample, { index }));
    } catch (error) {
      onStatus(t("删除样本失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, onStatus]);

  const resetLearning = useCallback(async () => {
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoResetLearning));
      onStatus(t("已清空学习样本，曲线回到默认值"));
    } catch (error) {
      onStatus(t("清空学习样本失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, onStatus]);

  /** Turn the built-in table on or off; it answers ahead of the toolbar presets. */
  const toggleDefaults = useCallback(async (enabled: boolean) => {
    setBusy(true);
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoSetDefaults, { enabled, entries: null }));
      onStatus(enabled ? t("系统预设已开启") : t("系统预设已关闭"));
    } catch (error) {
      onStatus(t("切换系统预设失败：{msg}", { msg: String(error) }));
    } finally {
      setBusy(false);
    }
  }, [adopt, onStatus]);

  /** First-run shortcut: the table as ordinary toolbar presets the player can press. */
  const importToToolbar = useCallback(() => {
    const added = onImportDefaults(defaults);
    onStatus(
      added > 0
        ? t("已导入 {n} 条曲速预设到悬浮条", { n: added })
        : t("悬浮条已有这些曲速，无需导入"),
    );
  }, [defaults, onImportDefaults, onStatus]);

  const openTable = useCallback(() => {
    setDraft(asDraft(defaults));
  }, [defaults]);

  const closeTable = useCallback(() => setDraft(null), []);

  const editRow = useCallback((index: number, field: keyof DraftRow, value: string) => {
    setDraft((rows) => rows?.map((row, i) => (i === index ? { ...row, [field]: value } : row)) ?? rows);
  }, []);

  const addRow = useCallback(() => {
    setDraft((rows) => {
      const base = rows ?? [];
      const last = base[base.length - 1];
      const bpm = last ? Math.min(BPM_MAX, Number(last.bpm) + 5) : 120;
      const width = last ? last.width : String(currentWidth);
      return [...base, { bpm: String(bpm), width }];
    });
  }, [currentWidth]);

  const removeRow = useCallback((index: number) => {
    setDraft((rows) => rows?.filter((_, i) => i !== index) ?? rows);
  }, []);

  /** Write the typed rows back; the backend filters, sorts and drops duplicate tempos. */
  const saveTable = useCallback(async () => {
    const rows: DefaultEntry[] = (draft ?? [])
      .map((row) => ({ bpm: Math.round(Number(row.bpm)), width: Math.round(Number(row.width)) }))
      .filter((row) => Number.isFinite(row.bpm) && Number.isFinite(row.width));
    setBusy(true);
    try {
      const next = await invokeTauri<AutoSnapshot>(commands.autoSetDefaults, {
        enabled: defaultsOn,
        entries: rows,
      });
      adopt(next);
      setDraft(null);
      onStatus(t("系统预设宽度表已保存：{n} 行", { n: next.defaults.length }));
    } catch (error) {
      onStatus(t("保存系统预设表失败：{msg}", { msg: String(error) }));
    } finally {
      setBusy(false);
    }
  }, [adopt, defaultsOn, draft, onStatus]);

  /** Throw the edits away and follow the rows the program ships again. */
  const resetTable = useCallback(async () => {
    try {
      const next = await invokeTauri<AutoSnapshot>(commands.autoResetDefaults);
      adopt(next);
      setDraft(asDraft(next.defaults));
      onStatus(t("已恢复系统默认宽度表"));
    } catch (error) {
      onStatus(t("恢复默认失败：{msg}", { msg: String(error) }));
    }
  }, [adopt, onStatus]);

  const regions = snapshot?.regions ?? [];
  const region = regions.find((entry) => entry.slot === slot);
  const lut = snapshot?.lut ?? [];
  const samples = snapshot?.samples ?? [];
  const anchors = snapshot?.anchors ?? [];
  const errorLine = preview?.error ?? snapshot?.lastError;
  // The engine reports a finished sentence in its own language; passing it through the
  // dictionary keeps a translated page from mixing scripts, and unknown wording simply
  // comes back unchanged.
  const errorText = errorLine ? t(errorLine) : null;
  const source = snapshot?.source;
  // Where the applied width came from, in the order the width chain ranks them.
  const sourceLabel =
    source === "preset"
      ? t("· 预设")
      : source === "sample"
        ? t("· 手动样本")
        : source === "default"
          ? t("· 系统预设")
          : source === "nearest"
            ? t("· 就近曲速")
            : source === "curve"
              ? t("· 曲线")
              : "";
  const calibrating = Boolean(snapshot?.calibrating);
  const needsCalibration = Boolean(snapshot?.needsCalibration);
  // Novice keeps the page to the reading, the width it holds and the switch; every
  // strip, slot and sample belongs to master.
  const master = mode === "master";

  const chooseSlot = (next: number) => {
    setSlot(next);
    setPreview(null);
  };

  return (
    <>
      {/* ---- 1. Where the tempo is read, and the live reading ---- */}
      <GlassCard className="shrink-0 px-3 py-2.5">
        <div className="flex items-center gap-2">
          <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("按曲速自动")}</span>
          <h2 className="shrink-0 text-[13px] font-bold">{t("BPM 自动挡屏")}</h2>
          <GlassTabs
            aria-label={t("自动挡屏显示模式")}
            options={[
              { value: "novice", label: t("菜鸟模式") },
              { value: "master", label: t("大师模式") },
            ]}
            value={mode}
            onValueChange={(next) => onModeChange(next as AutoPanelMode)}
            size="xs"
            className="ml-auto w-[132px] shrink-0"
            itemClassName="flex-1"
          />
          <span className="shrink-0 rounded-full bg-[#7867ff]/20 px-2 py-0.5 text-[11px] font-bold tabular-nums text-[color:var(--accent)]">
            {snapshot?.bpm ? `${snapshot.bpm} BPM` : t("未识别")}
          </span>
        </div>

        <div className="mt-1.5 flex items-start gap-2">
          <div className="min-w-0 flex-1">
            <Switch
              label={t("启用 BPM 自动挡屏")}
              // The line under the switch is the explanation either way, so a thin
              // tempo table states its condition without growing the fixed-height page.
              // Master carries the chain in the row below, so it keeps one line; a
              // refused switch still says why, in both modes.
              description={
                tooFewPresets
                  ? presetsHint
                  : master
                    ? undefined
                    : defaultsUsable
                      ? t("宽度按 手动点击预设 → 手动样本 → 系统预设 → 悬浮条预设 → 学习曲线 取值")
                      : t("宽度按预设 → 手动样本 → 就近曲速 → 学习曲线取值")
              }
              checked={Boolean(snapshot?.enabled)}
              onChange={(checked) => { if (!busy) void toggle(checked); }}
            />
          </div>
        </div>

        {/* The built-in table: on by default, answers ahead of the toolbar presets, and
            can be copied into the toolbar so a fresh install has buttons to press. The
            control reads as a switch — a lit dot and a tinted pill when it is on, a bare
            outline when it is off — because the two states have to be told apart at a glance. */}
        <div className="mt-0.5 flex items-center gap-1.5">
          <button
            type="button"
            role="switch"
            aria-checked={defaultsOn}
            onClick={() => { if (!busy) void toggleDefaults(!defaultsOn); }}
            className={`flex h-[22px] shrink-0 items-center gap-1.5 rounded-full pl-1.5 pr-2 text-[10px] leading-none ring-1 ring-inset transition-colors ${
              defaultsOn
                ? "bg-[#7867ff]/45 text-[color:var(--tx-hi)] ring-[#7867ff]/60 hover:bg-[#7867ff]/55"
                : "bg-transparent text-[color:var(--tx-2)] ring-white/15 hover:bg-[color:var(--fill-1)]"
            }`}
            title={t("系统预设优先于悬浮条预设；关闭后按悬浮条预设与学习曲线取值")}
          >
            <span
              aria-hidden="true"
              className={`h-[8px] w-[8px] rounded-full transition-colors ${
                defaultsOn
                  ? "bg-[color:var(--accent)] shadow-[0_0_6px_rgba(120,103,255,0.9)]"
                  : "bg-transparent ring-1 ring-inset ring-[color:var(--tx-3)]"
              }`}
            />
            <span className="font-bold">{t("系统预设")}</span>
            <span className={defaultsOn ? "font-bold text-[#d7d2ff]" : "text-[color:var(--tx-3)]"}>
              {defaultsOn ? t("已启用") : t("未启用")}
            </span>
          </button>
          <GlassButton
            size="sm"
            className="h-[22px] shrink-0 btn-label"
            onClick={() => importToToolbar()}
            disabled={!isTauri || defaults.length === 0}
          >
            {t("导入到悬浮条")}
          </GlassButton>
          {master && (
            <GlassButton size="sm" className="h-[22px] shrink-0 btn-label" onClick={() => openTable()}>
              {t("编辑预设表")}
            </GlassButton>
          )}
          <span
            className="min-w-0 flex-1 truncate text-[10px] text-[color:var(--tx-3)]"
            title={
              defaultsOn
                ? t("{n} 档基准，档间按直线插值", { n: defaults.length })
                : t("已关闭，按悬浮条预设与学习曲线取值")
            }
          >
            {defaultsOn
              ? t("{n} 档基准，档间按直线插值", { n: defaults.length })
              : t("已关闭，按悬浮条预设与学习曲线取值")}
          </span>
        </div>

        {master && (
          <>
            {/* Locate button, slot chips and the two preview buttons share one row:
                a second row here costs the two cards below more than they can spare. */}
            <div className="mt-1.5 flex items-center gap-1.5">
              <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void calibrate()} disabled={busy || calibrating}>
                {calibrating ? t("正在定位…") : t("自动定位")}
              </GlassButton>
              <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
                {regions.map((entry, index) => (
                  <button
                    key={entry.slot}
                    type="button"
                    onClick={() => chooseSlot(entry.slot)}
                    className={`${CHIP} shrink-0 ${
                      slot === entry.slot
                        ? "bg-[#7867ff]/25 font-bold text-[color:var(--accent)]"
                        : "bg-[color:var(--fill-1)] text-[color:var(--tx-2)]"
                    }`}
                    title={t("切换要预览的位置")}
                  >
                    {t("位置 {n}", { n: index + 1 })}
                  </button>
                ))}
                {regions.length === 0 && (
                  <span className="shrink-0 text-[10px] text-[color:var(--tx-3)]">{t("尚未定位")}</span>
                )}
              </div>
              <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void pickCorner()}>{t("手动框选")}</GlassButton>
              <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void runPreview()} disabled={busy}>{t("预览")}</GlassButton>
            </div>
          </>
        )}

        <div className="mt-1 flex items-center gap-2">
          <div className="min-w-0 flex-1">
            <p className="truncate text-[11px] text-[color:var(--tx-2)]">
              {preview?.text ? preview.text : snapshot?.lastText || t("尚未读取")}
            </p>
            <p className={`truncate text-[10px] ${errorText ? "text-[color:var(--warn)]" : "text-[color:var(--tx-3)]"}`}>
              {errorText
                ?? (calibrating
                  ? t("正在扫描游戏画面，寻找显示曲速的位置…")
                  : needsCalibration
                    ? t("尚未定位，开启后会在后台自动寻找")
                    : snapshot?.armed != null && snapshot?.scene === "select"
                      ? t("预备 {width} px · 进入游戏后应用", { width: snapshot.armed })
                      : snapshot?.scene === "play" && snapshot?.clock != null
                        ? t("曲目剩余 {clock} · 对局中", { clock: clockText(snapshot.clock) })
                        : region
                          ? t("跟随游戏窗口 · 位置 {n} · 每 0.4 秒读取", { n: region.slot + 1 })
                          : t("尚未定位"))}
            </p>
          </div>
          {/* The slot keeps its size whether or not a preview was taken: a docked
              strip must not push the rest of a fixed-height page around. */}
          <div className="h-8 w-[120px] shrink-0 overflow-hidden rounded">
            {master && preview && (
              <canvas ref={canvasRef} className="block h-full w-full rounded bg-black/60" />
            )}
          </div>
        </div>
      </GlassCard>

      {/* ---- 2. Master keeps the curve and the samples; novice keeps only the reading ---- */}
      {master ? (
        <div className="mt-1.5 grid min-h-0 flex-1 grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)] gap-2">
        <GlassCard className="flex min-h-0 flex-col overflow-hidden p-2">
          <div className="flex items-baseline gap-2">
            <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("宽度映射")}</span>
            <h2 className="shrink-0 text-[13px] font-bold">{t("锚点与曲线")}</h2>
            <span className="ml-auto min-w-0 truncate text-[10px] tabular-nums text-[color:var(--tx-2)]">
              {snapshot?.bpm
                ? `${snapshot.bpm} BPM → ${snapshot.width ?? currentWidth} px ${sourceLabel}`
                : t("尚无读数")}
            </span>
          </div>

          <div className="mt-0.5 flex h-[18px] shrink-0 flex-nowrap items-center gap-1 overflow-x-auto">
            {anchors.map((anchor) => (
              <button
                key={anchor.bpm}
                type="button"
                onClick={() => void removeAnchor(anchor.bpm)}
                className={`${CHIP} shrink-0 bg-[#f472b6]/15 text-[#f472b6]`}
                title={t("点击移除该锚点")}
              >
                {anchor.bpm} → {anchor.width} ×
              </button>
            ))}
            {anchors.length === 0 && (
              <span className="shrink-0 text-[9px] leading-none text-[color:var(--tx-3)]">{t("暂无锚点，曲线按默认斜率")}</span>
            )}
          </div>

          <div className="relative mt-1 min-h-[38px] flex-1">
            <svg viewBox="0 0 100 100" preserveAspectRatio="none" className="h-full w-full rounded-lg bg-[color:var(--fill-1)]">
              <line x1="0" y1="50" x2="100" y2="50" stroke="currentColor" strokeWidth="0.3" vectorEffect="non-scaling-stroke" className="text-white/10" />
              {lut.length > 0 && (
                <polyline
                  points={curvePoints(lut)}
                  fill="none"
                  stroke="#7867ff"
                  strokeWidth="1.4"
                  strokeLinejoin="round"
                  vectorEffect="non-scaling-stroke"
                />
              )}
              {samples.map((sample, index) => {
                const point = samplePoint(sample);
                return <circle key={`${sample.bpm}-${sample.at}-${index}`} cx={point.x} cy={point.y} r="1" fill="#4ade80" />;
              })}
              {anchors.map((anchor) => {
                const point = samplePoint({ bpm: anchor.bpm, width: anchor.width, at: 0 });
                return <rect key={`anchor-${anchor.bpm}`} x={point.x - 1.3} y={point.y - 1.3} width="2.6" height="2.6" fill="#f472b6" />;
              })}
            </svg>
            {lut.length === 0 && (
              <span className="pointer-events-none absolute inset-0 grid place-items-center text-[10px] text-[color:var(--tx-3)]">{t("曲线将在首次读取后显示")}</span>
            )}
          </div>

          <p className="mt-1 shrink-0 truncate text-[10px] text-[color:var(--tx-2)]">
            {t("斜率 {slope}：曲速越快，挡板越窄", { slope: (snapshot?.exponent ?? -1).toFixed(2) })}
          </p>

          <div className="mt-auto flex shrink-0 items-end gap-1.5 pt-1.5">
            <label className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className="text-[9px] leading-none text-[color:var(--tx-3)]">{t("BPM")}</span>
              <input type="number" min={BPM_MIN} max={BPM_MAX} value={anchorBpm} onChange={(event) => setAnchorBpm(event.target.value)} className={FIELD} />
            </label>
            <label className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className="text-[9px] leading-none text-[color:var(--tx-3)]">{t("宽度 px")}</span>
              <input type="number" min={WIDTH_MIN} max={WIDTH_MAX} placeholder={String(currentWidth)} value={anchorWidth} onChange={(event) => setAnchorWidth(event.target.value)} className={FIELD} />
            </label>
            <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void addAnchor()}>{t("添加")}</GlassButton>
          </div>
        </GlassCard>

        <GlassCard className="flex min-h-0 flex-col overflow-hidden p-2">
          <div className="flex items-baseline gap-2">
            <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("学习")}</span>
            <h2 className="shrink-0 text-[13px] font-bold">{t("手动调节样本")}</h2>
            <span className="ml-auto shrink-0 text-[10px] tabular-nums text-[color:var(--tx-3)]">{t("{n} 条", { n: samples.length })}</span>
          </div>

          <div className="mt-1 flex min-h-0 flex-1 flex-wrap content-start gap-1 overflow-y-auto">
            {samples.map((sample, index) => (
              <button
                key={`${sample.bpm}-${sample.at}`}
                type="button"
                onClick={() => void deleteSample(index)}
                className={`${CHIP} bg-[#4ade80]/15 text-[#4ade80]`}
                title={t("点击删除该样本")}
              >
                {sample.bpm} → {sample.width} ×
              </button>
            ))}
            {samples.length === 0 && (
              <div className="grid w-full flex-1 place-items-center rounded-lg bg-[color:var(--fill-1)] px-2 text-center text-[10px] leading-snug text-[color:var(--tx-3)]">
                {t("调节一次宽度并保持 10 秒，即可记为一条样本")}
              </div>
            )}
          </div>

          <div className="mt-1 flex shrink-0 items-center gap-1.5">
            <p className="min-w-0 flex-1 text-[10px] leading-snug text-[color:var(--tx-3)]">{t("样本按 30 天半衰期衰减；20 px、离邻近值过大的宽度与自动应用的宽度都不参与学习。")}</p>
            <GlassButton size="sm" className="h-[22px] shrink-0 btn-label" onClick={() => void resetLearning()}>{t("清空")}</GlassButton>
          </div>
        </GlassCard>
        </div>
      ) : (
        <GlassCard className="mt-1.5 flex min-h-0 flex-1 flex-col p-3">
          <div className="flex items-baseline gap-2">
            <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("当前取值")}</span>
            <h2 className="shrink-0 text-[13px] font-bold">{t("基础信息")}</h2>
            <span className="ml-auto shrink-0 text-[10px] text-[color:var(--tx-3)]">
              {snapshot?.enabled ? t("已启用") : t("未启用")}
            </span>
          </div>

          <div className="mt-auto flex items-baseline gap-1.5">
            <span className="text-[26px] font-bold leading-none tabular-nums text-[color:var(--accent)]">
              {snapshot?.bpm ?? "--"}
            </span>
            <span className="text-[10px] font-bold text-[color:var(--tx-2)]">BPM</span>
            <span className="mx-1 text-[15px] leading-none text-[color:var(--tx-3)]">→</span>
            <span className="text-[26px] font-bold leading-none tabular-nums">{snapshot?.width ?? currentWidth}</span>
            <span className="text-[10px] font-bold text-[color:var(--tx-2)]">px</span>
            <span className="ml-auto min-w-0 shrink-0 truncate text-[10px] text-[color:var(--tx-3)]">{sourceLabel}</span>
          </div>

          <p className="mt-2.5 text-[11px] leading-relaxed text-[color:var(--tx-2)]">
            {t("宽度按悬浮条里以此曲速命名的预设取值；没有对应预设时，用你手动调过的宽度与学习曲线补上。")}
          </p>

          <ol className="mt-2 flex flex-col gap-1 text-[10px] leading-snug text-[color:var(--tx-2)]">
            <li>{t("① 把常用曲速建成预设，名称写成「128bpm」这样即可。")}</li>
            <li>{t("② 打开上面的开关或按 F4，进入对局后自动套用宽度，曲目结束收回 20 px。")}</li>
            <li>{t("③ 也可以直接用系统预设宽度表：每一档曲速都有宽度，无需先建预设。")}</li>
          </ol>

          <p className="mt-auto pt-2 text-[10px] leading-snug text-[color:var(--tx-3)]">
            {t("识别位置由程序自动定位；需要调整识别位置、锚点或查看学习样本时，切换到大师模式。")}
          </p>
        </GlassCard>
      )}

      {/* The shipped table opened for editing: one pane over the fixed-height page, its
          own list scrolling so the page itself still never scrolls. */}
      {draft && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/35 p-3 backdrop-blur-[2px]">
          <GlassCard className="flex h-full max-h-[496px] w-full max-w-[420px] flex-col overflow-hidden p-3">
            <div className="flex items-baseline gap-2">
              <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("宽度映射")}</span>
              <h2 className="shrink-0 text-[13px] font-bold">{t("系统预设宽度表")}</h2>
              <span className="ml-auto shrink-0 text-[10px] tabular-nums text-[color:var(--tx-3)]">{t("{n} 条", { n: draft.length })}</span>
            </div>

            <p className="mt-1 shrink-0 text-[10px] leading-snug text-[color:var(--tx-3)]">
              {t("每一行是「曲速 → 宽度」；两行之间的曲速按直线插值，表外的曲速取最近一行的值。")}
            </p>

            <div className="mt-1.5 grid shrink-0 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] gap-1 pl-0.5 pr-1 text-[9px] leading-none text-[color:var(--tx-3)]">
              <span>{t("曲速")}</span>
              <span>{t("宽度 px")}</span>
              <span className="w-[26px]" aria-hidden="true" />
            </div>

            <div className="mt-1 grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] content-start gap-1 overflow-y-auto pr-1">
              {draft.map((row, index) => (
                <div key={index} className="contents">
                  <input
                    className={FIELD}
                    inputMode="numeric"
                    value={row.bpm}
                    aria-label={t("曲速")}
                    onChange={(event) => editRow(index, "bpm", event.target.value)}
                  />
                  <input
                    className={FIELD}
                    inputMode="numeric"
                    value={row.width}
                    aria-label={t("宽度 px")}
                    onChange={(event) => editRow(index, "width", event.target.value)}
                  />
                  <button
                    type="button"
                    onClick={() => removeRow(index)}
                    className={`${CHIP} h-[26px] shrink-0 bg-[#f472b6]/15 text-[#f472b6]`}
                    title={t("删除该行")}
                  >
                    ×
                  </button>
                </div>
              ))}
            </div>

            <div className="mt-1.5 flex shrink-0 items-center gap-1.5">
              <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => addRow()}>{t("添加一行")}</GlassButton>
              <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void resetTable()}>{t("恢复默认")}</GlassButton>
              <GlassButton size="sm" className="ml-auto h-[26px] shrink-0 btn-label" onClick={() => closeTable()}>{t("取消")}</GlassButton>
              <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void saveTable()} disabled={busy}>{t("保存")}</GlassButton>
            </div>
          </GlassCard>
        </div>
      )}
    </>
  );
}
