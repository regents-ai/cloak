export interface ModalRect {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export type ModalDismissSource = "backdrop" | "escape" | "close-button";

export function isOutsideModalClick(
  isSelfTarget: boolean,
  clientX: number,
  clientY: number,
  rect: ModalRect,
): boolean {
  if (!isSelfTarget) return false;
  return clientX < rect.left || clientX > rect.right || clientY < rect.top || clientY > rect.bottom;
}

/**
 * Decides whether dismissing a modal should be blocked.
 * - `busy` (in-flight tx, proof, save, or mandatory ack) blocks ALL dismissal paths.
 * - `editing` or `dirtyInputs` blocks accidental backdrop clicks and Escape/Ctrl+W,
 *   while still allowing the explicit Close ("X") button so the user is never trapped.
 */
export function shouldBlockModalDismiss(opts: {
  source: ModalDismissSource;
  busy?: boolean;
  editing?: boolean;
  dirtyInputs?: boolean;
}): boolean {
  if (opts.busy) return true;
  if (opts.source === "close-button") return false;
  return Boolean(opts.editing || opts.dirtyInputs);
}
