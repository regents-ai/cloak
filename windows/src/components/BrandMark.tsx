import type { SVGProps } from "react";

/**
 * Exact 13-block Regents Crown brand mark (34x34 blocks on a 36-unit pitch, 178x106 grid).
 */
const CROWN_BLOCKS: ReadonlyArray<readonly [number, number]> = [
  [0, 0],
  [72, 0],
  [144, 0],
  [0, 36],
  [36, 36],
  [72, 36],
  [108, 36],
  [144, 36],
  [0, 72],
  [36, 72],
  [72, 72],
  [108, 72],
  [144, 72],
];

export function RegentsCrownMark({
  className = "w-5 h-3.5",
  ...props
}: SVGProps<SVGSVGElement>) {
  return (
    <svg
      viewBox="0 0 178 106"
      fill="currentColor"
      aria-hidden="true"
      className={className}
      {...props}
    >
      {CROWN_BLOCKS.map(([x, y]) => (
        <rect key={`${x}-${y}`} x={x} y={y} width={34} height={34} rx={3} />
      ))}
    </svg>
  );
}

export function CloakTileLogo({ size = 28 }: { size?: number }) {
  return (
    <span
      aria-hidden="true"
      style={{
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.24),
        background: "#0A0A0A",
        color: "#F5F5F2",
        border: "1px solid rgba(245,245,242,0.14)",
      }}
      className="inline-flex shrink-0 items-center justify-center shadow-xs"
    >
      <RegentsCrownMark className="w-[62%] h-auto" />
    </span>
  );
}
