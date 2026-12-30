import type { SsoProvider } from "../types";

/** The logo of a sign-in service, or nothing for one that only this server knows. */
export function BrandIcon({ provider, size = 18 }: { provider: SsoProvider; size?: number }) {
  if (provider === "fixed") return null;
  // Zoho's is four squares in a row, and could not be recognized in the space of the others.
  const wide = provider === "zoho";
  return (
    <svg
      className="brand"
      width={wide ? size * 1.8 : size}
      height={wide ? size * 0.675 : size}
      viewBox={wide ? "0 6.5 24 9" : "0 0 24 24"}
      aria-hidden
    >
      {SHAPES[provider]}
    </svg>
  );
}

const SHAPES = {
  google: (
    <>
      <path
        fill="#4285f4"
        d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92a5.06 5.06 0 0 1-2.2 3.32v2.77h3.57c2.08-1.92 3.28-4.74 3.28-8.1z"
      />
      <path
        fill="#34a853"
        d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84A11 11 0 0 0 12 23z"
      />
      <path fill="#fbbc05" d="M5.84 14.09a6.6 6.6 0 0 1 0-4.18V7.07H2.18a11 11 0 0 0 0 9.86l3.66-2.84z" />
      <path
        fill="#ea4335"
        d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1a11 11 0 0 0-9.82 6.07l3.66 2.84C6.71 7.31 9.14 5.38 12 5.38z"
      />
    </>
  ),
  microsoft: (
    <>
      <path fill="#f25022" d="M1 1h10.5v10.5H1z" />
      <path fill="#7fba00" d="M12.5 1H23v10.5H12.5z" />
      <path fill="#00a4ef" d="M1 12.5h10.5V23H1z" />
      <path fill="#ffb900" d="M12.5 12.5H23V23H12.5z" />
    </>
  ),
  zoho: (
    <g fill="none" strokeWidth="1.5">
      <rect stroke="#e42527" x="1" y="8.4" width="5.2" height="5.2" rx="0.6" transform="rotate(-9 3.6 11)" />
      <rect stroke="#089949" x="6.8" y="8.3" width="5.2" height="5.2" rx="0.6" transform="rotate(24 9.4 10.9)" />
      <rect stroke="#226db4" x="12.2" y="8.4" width="5.2" height="5.2" rx="0.6" transform="rotate(-8 14.8 11)" />
      <rect stroke="#f9b21d" x="18" y="8.4" width="5.2" height="5.2" rx="0.6" />
    </g>
  ),
};
