import { useEffect, useState } from "react";
import { PlainPanel, PlainPill } from "./plain-surface";
import { t } from "../../shared/i18n";

type OnboardingWizardProps = {
  open: boolean;
  runningAsAdmin: boolean;
  onSelectWindow: () => void;
  onRelaunchAsAdmin: () => void;
  onFinish: () => void;
};

const STEPS = [
  t("功能概览"),
  t("管理员权限"),
  t("选择窗口"),
  t("悬浮条与托盘"),
  t("快捷键与配置"),
] as const;

/**
 * First-run guide, five short pages.
 *
 * The surfaces come from ./plain-surface: this is a `position: fixed` overlay, and
 * the app's WebGL glass paints a displaced copy of its own content when it sits in
 * one. The panel and pills here keep the glass look with gradients and insets only.
 *
 * The card never scrolls: each page is short enough for the 552 × 552 main window.
 */
export function OnboardingWizard({
  open,
  runningAsAdmin,
  onSelectWindow,
  onRelaunchAsAdmin,
  onFinish,
}: OnboardingWizardProps) {
  const [step, setStep] = useState(0);

  useEffect(() => {
    if (open) setStep(0);
  }, [open]);

  // The guide owns Escape while it is up.
  useEffect(() => {
    if (!open) return;
    document.body.dataset.modal = "1";
    return () => {
      delete document.body.dataset.modal;
    };
  }, [open]);

  if (!open) return null;

  const last = step === STEPS.length - 1;

  return (
    // Opaque, too: nothing of the main window is meant to show through the guide.
    // The veil and the panel below both come from the theme tokens, so the guide is
    // light on a light desktop and dark on a dark one, like every other surface.
    <div className="fixed inset-0 z-50 flex items-center justify-center overflow-hidden p-3" style={{ background: "var(--guide-veil)" }}>
      <PlainPanel className="flex w-full max-w-[430px] flex-col gap-2 p-4">
        <div className="flex items-center justify-between">
          <span className="text-[11px] font-bold tracking-[0.13em] text-[color:var(--accent)]">
            {t("第 {n} 步 / 共 {total} 步", { n: step + 1, total: STEPS.length })}
          </span>
          <div className="flex items-center gap-1">
            {STEPS.map((label, index) => (
              <span
                key={label}
                className="h-1.5 rounded-full transition-all duration-200"
                style={{
                  width: index === step ? 14 : 6,
                  background: index === step ? "var(--accent)" : "var(--fill-3)",
                }}
              />
            ))}
          </div>
        </div>

        {step === 0 && (
          <div className="flex flex-col gap-1.5">
            <h2 className="text-[16px] font-bold text-[color:var(--tx-hi)]">{t("只做一件事：收窄可视范围")}</h2>
            <p className="text-[12px] leading-relaxed text-[color:var(--tx-2)]">
              {t("选定游戏窗口后，左右两侧各覆盖一块对称挡板，可见键位范围随之缩小，视觉干扰减少。")}
            </p>
            <ul className="flex flex-col gap-1 text-[12px] leading-snug text-[color:var(--tx-1)]">
              <li>{t("· 自动优先识别 audition.exe，未找到时识别 BeatWorld.exe")}</li>
              <li>{t("· 宽度 20–500 px、高度与垂直位置均可调整，常用组合可存为预设")}</li>
              <li>{t("· 挡板可为纯色或自定义背景图，亦可临时开启宽度刻度对齐")}</li>
            </ul>
          </div>
        )}

        {step === 1 && (
          <div className="flex flex-col gap-1.5">
            <h2 className="text-[16px] font-bold text-[color:var(--tx-hi)]">{t("建议先授予管理员权限")}</h2>
            <p className="text-[12px] leading-relaxed text-[color:var(--tx-2)]">
              {t("游戏窗口的层级高于普通程序。普通权限下，挡板会被游戏盖住，鼠标也点不到挡板。")}
            </p>
            <ul className="flex flex-col gap-1 text-[12px] leading-snug text-[color:var(--tx-1)]">
              <li>{t("· 点击主窗口右上角的盾牌图标（以管理员身份重新启动），在系统弹窗中选择「是」")}</li>
              <li>{t("· 也可右键程序或快捷方式，选择「以管理员身份运行」")}</li>
              <li>{t("· 取消提权不影响常规使用，仅游戏内无法操作挡板")}</li>
              <li>{t("· 提权重启后，设置、预设与快捷键均会保留")}</li>
            </ul>
            <div className="mt-0.5 flex items-center gap-2">
              {runningAsAdmin ? (
                <span className="text-[12px] font-semibold text-[color:var(--ok)]">{t("✓ 当前已是管理员身份")}</span>
              ) : (
                <PlainPill variant="primary" onClick={onRelaunchAsAdmin}>{t("现在提权重启")}</PlainPill>
              )}
            </div>
          </div>
        )}

        {step === 2 && (
          <div className="flex flex-col gap-1.5">
            <h2 className="text-[16px] font-bold text-[color:var(--tx-hi)]">{t("选择窗口后即可开始")}</h2>
            <p className="text-[12px] leading-relaxed text-[color:var(--tx-2)]">
              {t("点击「点选窗口」后，将鼠标移至游戏窗口并单击，挡板即贴合该窗口并跟随移动。")}
            </p>
            <ul className="flex flex-col gap-1 text-[12px] leading-snug text-[color:var(--tx-1)]">
              <li>{t("· 更换或重开游戏窗口后无需重新选择，挡板会自动跟随")}</li>
              <li>{t("· 选中挡板后可用方向键调整宽度：↑ 与 → 加长，↓ 与 ← 缩短；5 秒无操作自动取消选中")}</li>
            </ul>
            <div className="mt-0.5 flex items-center gap-2">
              <PlainPill onClick={onSelectWindow}>{t("点选窗口")}</PlainPill>
              <span className="text-[11px] text-[color:var(--tx-3)]">{t("也可稍后在「控制台」中选择")}</span>
            </div>
          </div>
        )}

        {step === 3 && (
          <div className="flex flex-col gap-1.5">
            <h2 className="text-[16px] font-bold text-[color:var(--tx-hi)]">{t("主窗口收起后仍可调节")}</h2>
            <p className="text-[12px] leading-relaxed text-[color:var(--tx-2)]">
              {t("玩游戏时无需来回切换窗口。悬浮条集中放置预设与常用开关，托盘菜单涵盖全部功能。")}
            </p>
            <ul className="flex flex-col gap-1 text-[12px] leading-snug text-[color:var(--tx-1)]">
              <li>{t("· 程序窗口处于前台时，按 F12 显示 / 隐藏悬浮条")}</li>
              <li>{t("· 「设置」中可设为随程序启动显示，或最小化主窗口时显示")}</li>
              <li>{t("· 关闭按钮默认退出；可改为收至托盘，托盘图标继续工作")}</li>
              <li>{t("· 托盘菜单可切换挡板显隐、套用预设、导入导出配置")}</li>
            </ul>
          </div>
        )}

        {step === 4 && (
          <div className="flex flex-col gap-1.5">
            <h2 className="text-[16px] font-bold text-[color:var(--tx-hi)]">{t("快捷键与配置可自行设定")}</h2>
            <p className="text-[12px] leading-relaxed text-[color:var(--tx-2)]">
              {t("默认 F3 显示 / 隐藏挡板，F4 开启 / 关闭自动挡屏，F5 显示 / 隐藏刻度，Esc 一键缩至最短宽度，Ctrl+N 新增预设；F12 显示悬浮条，游戏窗口位于前台时同样可用。")}
            </p>
            <ul className="flex flex-col gap-1 text-[12px] leading-snug text-[color:var(--tx-1)]">
              <li>{t("· 「快捷键」页可逐项修改，Esc 本身亦可绑定；录制中点击「取消」放弃")}</li>
              <li>{t("· 配置可导出为 JSON，更换电脑或分享给他人后导入")}</li>
              <li>{t("· 控制台「兼容性」会检查 DPI 缩放、独占全屏等需要留意的情况")}</li>
            </ul>
          </div>
        )}

        <div className="mt-1 flex items-center justify-between gap-2 border-t border-[color:var(--line-1)] pt-2.5">
          <PlainPill onClick={onFinish}>{t("跳过引导")}</PlainPill>
          <div className="flex items-center gap-2">
            {step > 0 && (
              <PlainPill onClick={() => setStep((current) => current - 1)}>{t("上一步")}</PlainPill>
            )}
            {last ? (
              <PlainPill variant="primary" onClick={onFinish}>{t("开始使用")}</PlainPill>
            ) : (
              <PlainPill variant="primary" onClick={() => setStep((current) => current + 1)}>{t("下一步")}</PlainPill>
            )}
          </div>
        </div>
      </PlainPanel>
    </div>
  );
}
