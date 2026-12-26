export type Pos = { pan: number; tilt: number };

const SETTLED_DEG = 2;

// The firmware clamps the target and adds idle motion to it, so the
// reported pose comes near the target but does not match it.
function isNear(a: Pos, b: Pos): boolean {
  return Math.abs(a.pan - b.pan) <= SETTLED_DEG && Math.abs(a.tilt - b.tilt) <= SETTLED_DEG;
}

export function heldTarget(sent: Pos | null, reported: Pos | null): Pos | null {
  return sent && reported && isNear(sent, reported) ? null : sent;
}
