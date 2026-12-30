import { useEffect, useState } from "react";
import { PlainDialog, PlainPanel, PlainPill } from "./plain-surface";
import {
  defaults,
  MASK_WIDTH_MAX,
  PRESET_BPM_MAX,
  PRESET_BPM_MIN,
  presetLabel,
  type WidthPreset,
} from "@/shared/settings";
import { t } from "../../shared/i18n";

type Props = {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  presets: WidthPreset[];
  currentWidth: number;
  onSubmit: (bpm: number | null, width: number, index: number | "new") => void;
};

const FIELD = "h-11 rounded-full bg-[color:var(--fill-1)] px-4 text-sm text-[color:var(--tx-hi)] outline-none ring-1 ring-white/10 ring-inset focus:ring-[#7867ff]/60";

/**
 * Add or overwrite a width preset. A preset is keyed by its BPM — that number is
 * what the automatic width matches against — so the form asks for the tempo and
 * builds the label itself.
 */
export function PresetDialog({ open, onOpenChange, presets, currentWidth, onSubmit }: Props) {
  const [target, setTarget] = useState<string>("new");
  const [bpmText, setBpmText] = useState<string>("");
  const [widthText, setWidthText] = useState<string>(String(currentWidth));
  const [draftWidth, setDraftWidth] = useState<number>(currentWidth);

  useEffect(() => {
    if (open) {
      setTarget(presets.length < 30 ? "new" : "0");
      setBpmText("");
      setWidthText(String(currentWidth));
      setDraftWidth(currentWidth);
    }
  }, [open, presets.length, currentWidth]);

  const updateBpm = (nextTarget: string) => {
    if (nextTarget === "new") {
      setBpmText("");
      return;
    }
    const preset = presets[Number(nextTarget)];
    setBpmText(preset?.bpm === null || preset === undefined ? "" : String(preset.bpm));
  };

  const parsedBpm = Math.round(Number(bpmText));
  const bpmValid = Number.isInteger(parsedBpm) && parsedBpm >= PRESET_BPM_MIN && parsedBpm <= PRESET_BPM_MAX;

  const handleSubmit = () => {
    if (!bpmValid || !Number.isFinite(draftWidth)) return;
    onSubmit(parsedBpm, draftWidth, target === "new" ? "new" : Number(target));
    onOpenChange(false);
  };

  const options = presets.length < 30 ? [<option key="new" value="new">{t("新增预设")}</option>] : [];
  presets.forEach((preset, index) => {
    options.push(
      <option key={index} value={String(index)}>{t("覆盖：{name}（{width} px）", { name: presetLabel(preset), width: preset.width })}</option>,
    );
  });

  return (
    <PlainDialog open={open} onClose={() => onOpenChange(false)}>
      <PlainPanel className="flex flex-col gap-1 p-4">
        <h2 className="text-[16px] font-bold text-[color:var(--tx-hi)]">{t("添加或覆盖 BPM 预设")}</h2>
        <p className="text-[12px] leading-relaxed text-[color:var(--tx-2)]">
          {t("为某个 BPM 保存挡板宽度，自动挡屏会优先套用。")}
        </p>

        <div className="flex flex-col gap-3 py-3">
          <label className="flex flex-col gap-1.5">
            <span className="text-[12px] text-[color:var(--tx-2)]">{t("操作")}</span>
            <select
              aria-label={t("操作")}
              value={target}
              onChange={(e) => { setTarget(e.target.value); updateBpm(e.target.value); }}
              className={FIELD}
            >
              {options}
            </select>
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="text-[12px] text-[color:var(--tx-2)]">{t("BPM 数值（60–220）")}</span>
            <input
              type="number"
              aria-label={t("BPM 数值（60–220）")}
              min={PRESET_BPM_MIN}
              max={PRESET_BPM_MAX}
              step={1}
              inputMode="numeric"
              value={bpmText}
              placeholder="128"
              onChange={(e) => setBpmText(e.target.value)}
              className={FIELD}
            />
            <span className="px-1 text-[11px] text-[color:var(--tx-3)]">{t("名称按 BPM 自动生成，如 128 BPM")}</span>
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="text-[12px] text-[color:var(--tx-2)]">{t("宽度（px）")}</span>
            <input
              type="number"
              aria-label={t("预设宽度")}
              min={20}
              max={MASK_WIDTH_MAX}
              step={1}
              value={widthText}
              onChange={(e) => {
                setWidthText(e.target.value);
                const parsed = Number(e.target.value);
                if (Number.isFinite(parsed)) setDraftWidth(parsed);
              }}
              onBlur={() => setWidthText(String(draftWidth))}
              className={FIELD}
            />
          </label>
        </div>

        <div className="mt-1 flex items-center justify-end gap-2 border-t border-[color:var(--line-1)] pt-2.5">
          <PlainPill onClick={() => onOpenChange(false)}>{t("取消")}</PlainPill>
          <PlainPill variant="primary" onClick={handleSubmit}>{t("保存")}</PlainPill>
        </div>
      </PlainPanel>
    </PlainDialog>
  );
}

export { defaults };
