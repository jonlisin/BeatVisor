// Types and limits shared by the BPM panel and the main window.
//
// These mirror `src-tauri/src/bpm/model.rs`: the same 60–220 tempo window and the
// same 20–500 px width range the rest of the app already enforces.

export const BPM_MIN = 60;
export const BPM_MAX = 220;
export const WIDTH_MIN = 20;
export const WIDTH_MAX = 500;

/**
 * Tempo presets the reader needs before it can be switched on.
 *
 * It leans on that table: with a thin one most songs would fall back to the learned
 * curve, so switching it on is refused rather than quietly giving worse widths than
 * the player's own presets. Mirrors `PRESETS_NEEDED` in `src-tauri/src/bpm/mod.rs`.
 */
export const PRESETS_NEEDED = 10;

export type RegionProfile = {
  /** 0–2: which of the three BPM spots this box belongs to. */
  slot: number;
  /** Fractions of the game's client area, so one calibration fits every resolution. */
  fx: number;
  fy: number;
  fw: number;
  fh: number;
  /** True once the automatic locator found this box. */
  auto: boolean;
};

export type Anchor = { bpm: number; width: number };

/** One row of the built-in width table. */
export type DefaultEntry = { bpm: number; width: number };

/** Tempo step of the shipped table: 60, 65, … 220. */
export const DEFAULT_STEP = 5;

export type Sample = { bpm: number; width: number; at: number };

/** Which screen the reader believes it is watching. */
export type Scene = "unknown" | "select" | "play";

export type AutoSnapshot = {
  enabled: boolean;
  /** The BPM boxes, in slot order. */
  regions: RegionProfile[];
  /** True while the boxes are still the seeded guess and the locator has not run. */
  needsCalibration: boolean;
  /** True while a scan is running right now. */
  calibrating: boolean;
  /** The same strips resolved to screen pixels; empty while the game window is gone. */
  resolved: StripRect[];
  /** True when left/top are offsets inside the game window rather than the desktop. */
  following: boolean;
  screenWidth: number;
  screenHeight: number;
  bpm: number | null;
  width: number | null;
  /**
   * Where the applied width came from, strongest first: a preset naming this
   * tempo, the player's own widths at this tempo, the built-in table, the
   * nearest tempo they named, or the learned curve.
   */
  source: "preset" | "sample" | "default" | "nearest" | "curve" | null;
  lastText: string;
  lastError: string | null;
  /** 60–220, index 0 is BPM 60. */
  lut: number[];
  anchors: Anchor[];
  samples: Sample[];
  priorBpm: number;
  priorWidth: number;
  /** Fitted slope: negative means a faster song gets a narrower shade. */
  exponent: number;
  overriding: boolean;
  /** Width the shade is showing, as last reported by a window. */
  shadeWidth: number | null;
  /** Width held back while the shade sits at its shortest in the song list. */
  armed: number | null;
  /** "select" while waiting for the match, "play" once readings apply at once. */
  scene: Scene;
  /** Seconds left on the song clock the game prints in its song panel. */
  clock: number | null;
  /** True while the built-in table answers ahead of the presets. */
  defaultsEnabled: boolean;
  /** The built-in table's rows, edited or as shipped. */
  defaults: DefaultEntry[];
};

export type PreviewResult = {
  width: number;
  height: number;
  /** RGBA pixels, base64-encoded. */
  image: string;
  text: string;
  bpm: number | null;
  /** Width the model would apply for that tempo. */
  shade: number | null;
  error: string | null;
};

export type CursorAndScreen = {
  x: number;
  y: number;
  screenLeft: number;
  screenTop: number;
  screenWidth: number;
  screenHeight: number;
  /** True when x/y are offsets inside the followed window's client area. */
  relative: boolean;
};

/** Where the framed strip actually sits on screen this tick. */
export type StripRect = {
  left: number;
  top: number;
  width: number;
  height: number;
  relative: boolean;
};

export type AutoReading = { bpm: number; width: number; text: string };

/** "05:31" out of 331 seconds, the shape the game prints on its song panel. */
export function clockText(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${String(minutes).padStart(2, "0")}:${String(rest).padStart(2, "0")}`;
}

/** The slot the preview is drawn into, in CSS pixels. */
export const PREVIEW_SLOT = { width: 120, height: 32 };

/**
 * Paint a base64 RGBA buffer into a canvas so the panel shows exactly what OCR sees.
 *
 * The strip is fitted inside the fixed slot and letterboxed rather than stretched:
 * the canvas keeps its one size whatever the crop's aspect, so showing a preview
 * never changes the height of the page it sits on.
 */
export function paintPreview(canvas: HTMLCanvasElement, preview: PreviewResult): void {
  const binary = atob(preview.image);
  const pixels = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    pixels[index] = binary.charCodeAt(index);
  }
  const strip = document.createElement("canvas");
  strip.width = preview.width;
  strip.height = preview.height;
  const stripContext = strip.getContext("2d");
  if (!stripContext || preview.width < 1 || preview.height < 1) return;
  stripContext.putImageData(
    new ImageData(new Uint8ClampedArray(pixels.buffer), preview.width, preview.height),
    0,
    0,
  );

  canvas.width = PREVIEW_SLOT.width;
  canvas.height = PREVIEW_SLOT.height;
  const context = canvas.getContext("2d");
  if (!context) return;
  context.clearRect(0, 0, canvas.width, canvas.height);
  const fit = Math.min(
    PREVIEW_SLOT.width / preview.width,
    PREVIEW_SLOT.height / preview.height,
  );
  const width = Math.max(1, Math.floor(preview.width * fit));
  const height = Math.max(1, Math.floor(preview.height * fit));
  context.imageSmoothingEnabled = false;
  context.drawImage(
    strip,
    Math.floor((PREVIEW_SLOT.width - width) / 2),
    Math.floor((PREVIEW_SLOT.height - height) / 2),
    width,
    height,
  );
}

/** Polyline points for the learned curve, in a 0–100 × 0–100 box. */
export function curvePoints(lut: number[]): string {
  if (!lut.length) return "";
  const span = WIDTH_MAX - WIDTH_MIN;
  return lut
    .map((width, index) => {
      const x = (index / Math.max(lut.length - 1, 1)) * 100;
      const y = 100 - ((Math.max(WIDTH_MIN, Math.min(WIDTH_MAX, width)) - WIDTH_MIN) / span) * 100;
      return `${x.toFixed(2)},${y.toFixed(2)}`;
    })
    .join(" ");
}

/** Position of one sample inside the same 0–100 × 0–100 box. */
export function samplePoint(sample: Sample): { x: number; y: number } {
  const span = WIDTH_MAX - WIDTH_MIN;
  return {
    x: ((Math.max(BPM_MIN, Math.min(BPM_MAX, sample.bpm)) - BPM_MIN) / (BPM_MAX - BPM_MIN)) * 100,
    y: 100 - ((Math.max(WIDTH_MIN, Math.min(WIDTH_MAX, sample.width)) - WIDTH_MIN) / span) * 100,
  };
}
