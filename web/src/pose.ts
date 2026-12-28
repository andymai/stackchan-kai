export type Pos = { pan: number; tilt: number };

const SETTLED_DEG = 2;

// The same limits as `Pose::clamped` in `crates/stackchan-core/src/head.rs`.
const MAX_PAN_DEG = 45;
const MIN_TILT_DEG = 0;
const MAX_TILT_DEG = 30;

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

const reachable = (p: Pos): Pos => ({
  pan: clamp(p.pan, -MAX_PAN_DEG, MAX_PAN_DEG),
  tilt: clamp(p.tilt, MIN_TILT_DEG, MAX_TILT_DEG),
});

// The firmware adds idle motion to the target, so the reported pose comes
// near the target but does not match it.
function isNear(a: Pos, b: Pos): boolean {
  return Math.abs(a.pan - b.pan) <= SETTLED_DEG && Math.abs(a.tilt - b.tilt) <= SETTLED_DEG;
}

export function heldTarget(sent: Pos | null, reported: Pos | null): Pos | null {
  return sent && reported && isNear(reachable(sent), reported) ? null : sent;
}
