// "BPM 自动" panel: frame the strip the game prints the tempo in, watch the
// reading, and steer the width model with anchors and learned samples.
//
// The window is a fixed 552 px tall frame with no page scrolling, so the three
// sections are laid out as one full-width card plus a two-column pair below it.

import { useCallback, useEffect, useRef, useState } from "react";
import { GlassButton, GlassCard } from "@/components/liquid-glass";
import { Switch } from "@/components/liquid-glass/controls/Switch";
import { isTauri, invokeTauri, listenTauri, commands, events } from "@/shared/tauri";
import {
  BPM_MIN,
  BPM_MAX,
  WIDTH_MIN,
  WIDTH_MAX,
  curvePoints,
  paintPreview,
  samplePoint,
  type AutoReading,
  type AutoSnapshot,
  type CursorAndScreen,
  type PreviewResult,
} from "@/shared/auto-bpm";
import { t } from "../../shared/i18n";

const FIELD =
  "h-[26px] w-full min-w-0 rounded-full bg-[color:var(--fill-1)] px-2.5 text-[11px] tabular-nums text-[color:var(--tx-hi)] outline-none ring-1 ring-white/10 ring-inset focus:ring-[#7867ff]/60";

const CHIP =
  "rounded-full px-1.5 py-0.5 text-[10px] leading-none tabular-nums";

type Props = {
  currentWidth: number;
  onStatus: (text: string) => void;
};

export function AutoBpmPanel({ currentWidth, onStatus }: Props) {
  const [snapshot, setSnapshot] = useState<AutoSnapshot | null>(null);
  const [draft, setDraft] = useState({ left: 0, top: 0, width: 240, height: 48 });
  const [preview, setPreview] = useState<PreviewResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [anchorBpm, setAnchorBpm] = useState("");
  const [anchorWidth, setAnchorWidth] = useState("");
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const adopt = useCallback((next: AutoSnapshot) => {
    setSnapshot(next);
    if (next.region) {
      setDraft({
        left: next.region.left,
        top: next.region.top,
        width: next.region.width,
        height: next.region.height,
      });
    }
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
    void listenTauri<unknown>(events.autoLearned, () => {
      void reload();
    }).then((stop) => stops.push(stop));
    return () => {
      stops.forEach((stop) => stop());
    };
  }, [reload]);

  // Paint the last preview once React has the canvas on screen.
  useEffect(() => {
    if (preview && canvasRef.current) paintPreview(canvasRef.current, preview);
  }, [preview]);

  const toggle = useCallback(async (enabled: boolean) => {
    setBusy(true);
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoSetEnabled, { enabled }));
      onStatus(enabled ? t("已开启 BPM 自动挡屏") : t("已关闭 BPM 自动挡屏"));
    } catch (error) {
      onStatus(t("切换 BPM 自动挡屏失败：{msg}", { msg: String(error) }));
    } finally {
      setBusy(false);
    }
  }, [adopt, onStatus]);

  const pickCorner = useCallback(async () => {
    try {
      const cursor = await invokeTauri<CursorAndScreen>(commands.autoCursorAndScreen);
      setDraft((previous) => ({ ...previous, left: cursor.x, top: cursor.y }));
      onStatus(
        cursor.relative
          ? t("已取光标位置（相对游戏窗口）{x}, {y} 作为区域左上角", { x: cursor.x, y: cursor.y })
          : t("已取光标位置 {x}, {y} 作为区域左上角", { x: cursor.x, y: cursor.y }),
      );
    } catch (error) {
      onStatus(t("读取光标位置失败：{msg}", { msg: String(error) }));
    }
  }, [onStatus]);

  const saveAndPreview = useCallback(async () => {
    setBusy(true);
    try {
      adopt(await invokeTauri<AutoSnapshot>(commands.autoSetRegion, {
        left: Math.round(draft.left),
        top: Math.round(draft.top),
        width: Math.round(draft.width),
        height: Math.round(draft.height),
      }));
      const result = await invokeTauri<PreviewResult>(commands.autoPreview);
      setPreview(result);
      if (result.bpm) {
        onStatus(t("识别到 BPM {bpm}，对应宽度 {width} px", { bpm: result.bpm, width: result.shade ?? currentWidth }));
      } else if (result.error) {
        onStatus(result.error);
      }
    } catch (error) {
      onStatus(t("预览失败：{msg}", { msg: String(error) }));
    } finally {
      setBusy(false);
    }
  }, [adopt, currentWidth, draft, onStatus]);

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

  const region = snapshot?.region;
  const lut = snapshot?.lut ?? [];
  const samples = snapshot?.samples ?? [];
  const anchors = snapshot?.anchors ?? [];
  const errorLine = preview?.error ?? snapshot?.lastError;

  return (
    <>
      {/* ---- 1. Capture region and the live reading ---- */}
      <GlassCard className="shrink-0 p-3">
        <div className="flex items-baseline gap-2">
          <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("按曲速自动")}</span>
          <h2 className="shrink-0 text-[13px] font-bold">{t("BPM 自动挡屏")}</h2>
          <span className="ml-auto shrink-0 rounded-full bg-[#7867ff]/20 px-2 py-0.5 text-[11px] font-bold tabular-nums text-[color:var(--accent)]">
            {snapshot?.bpm ? `${snapshot.bpm} BPM` : t("未识别")}
          </span>
        </div>

        <div className="mt-1.5 flex items-start gap-2">
          <div className="min-w-0 flex-1">
            <Switch
              label={t("启用 BPM 自动挡屏")}
              description={t("读取游戏界面上的 BPM，自动调整挡板宽度")}
              checked={Boolean(snapshot?.enabled)}
              onChange={(checked) => { if (!busy) void toggle(checked); }}
            />
          </div>
        </div>

        <div className="mt-2 grid grid-cols-4 gap-1.5">
          {([
            ["左", "left"],
            ["上", "top"],
            ["宽", "width"],
            ["高", "height"],
          ] as const).map(([label, key]) => (
            <label key={key} className="flex min-w-0 flex-col gap-1">
              <span className="text-[10px] text-[color:var(--tx-3)]">{t(label)}</span>
              <input
                type="number"
                aria-label={t(label)}
                value={draft[key]}
                onChange={(event) => {
                  const parsed = Number(event.target.value);
                  if (Number.isFinite(parsed)) setDraft((previous) => ({ ...previous, [key]: parsed }));
                }}
                className={FIELD}
              />
            </label>
          ))}
        </div>

        <div className="mt-1.5 flex items-center gap-2">
          <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void pickCorner()}>{t("取光标左上角")}</GlassButton>
          <GlassButton size="sm" className="h-[26px] shrink-0 btn-label" onClick={() => void saveAndPreview()} disabled={busy}>{t("保存并预览")}</GlassButton>
          <div className="min-w-0 flex-1">
            <p className="truncate text-[11px] text-[color:var(--tx-2)]">
              {preview?.text ? preview.text : snapshot?.lastText || t("尚未读取")}
            </p>
            <p className="truncate text-[10px] text-[color:var(--tx-3)]">
              {region
                ? `${snapshot?.following ? t("游戏窗口内") : t("桌面坐标")} · ${region.width}×${region.height}`
                : t("尚未保存识别区域")}
            </p>
          </div>
          {preview && (
            <canvas
              ref={canvasRef}
              className="h-8 max-w-[120px] shrink-0 rounded bg-black/60"
              style={{ imageRendering: "pixelated" }}
            />
          )}
        </div>
        {errorLine && <p className="mt-1 truncate text-[10px] leading-snug text-[color:var(--warn)]">{errorLine}</p>}
      </GlassCard>

      {/* ---- 2. The curve, and the samples it learned from ---- */}
      <div className="mt-1.5 grid min-h-0 flex-1 grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)] gap-2">
        <GlassCard className="flex min-h-0 flex-col p-2.5">
          <div className="flex items-baseline gap-2">
            <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("宽度映射")}</span>
            <h2 className="shrink-0 text-[13px] font-bold">{t("锚点与曲线")}</h2>
            <span className="ml-auto min-w-0 truncate text-[10px] tabular-nums text-[color:var(--tx-2)]">
              {snapshot?.bpm
                ? `${snapshot.bpm} BPM → ${snapshot.width ?? currentWidth} px`
                : t("尚无读数")}
            </span>
          </div>

          <div className="relative mt-1 h-[56px] shrink-0">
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

          <div className="mt-auto flex shrink-0 items-end gap-1.5">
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

          <div className="mt-1 flex h-[22px] shrink-0 flex-nowrap items-center gap-1 overflow-x-auto">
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
          </div>
        </GlassCard>

        <GlassCard className="flex min-h-0 flex-col p-2.5">
          <div className="flex items-baseline gap-2">
            <span className="shell-eyebrow shrink-0 whitespace-nowrap font-bold uppercase tracking-[0.13em] text-[color:var(--accent)]">{t("学习")}</span>
            <h2 className="shrink-0 text-[13px] font-bold">{t("手动调节样本")}</h2>
            <span className="ml-auto shrink-0 text-[10px] tabular-nums text-[color:var(--tx-3)]">{t("{n} 条", { n: samples.length })}</span>
          </div>

          <div className="mt-1.5 flex min-h-0 flex-1 flex-wrap content-start gap-1 overflow-y-auto">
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

          <div className="mt-1.5 flex shrink-0 items-center gap-1.5">
            <p className="min-w-0 flex-1 text-[10px] leading-snug text-[color:var(--tx-3)]">{t("样本按 30 天半衰期衰减；自动值不会被学习。")}</p>
            <GlassButton size="sm" className="h-[24px] shrink-0 btn-label" onClick={() => void resetLearning()}>{t("清空")}</GlassButton>
          </div>
        </GlassCard>
      </div>
    </>
  );
}
