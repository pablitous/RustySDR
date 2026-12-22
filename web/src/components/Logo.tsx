// Medio engranaje (Rust) que se vuelve ondas de radio. El mismo dibujo está en `public/favicon.svg`.
const GEAR =
  'M32 54.5A22.5 22.5 0 0 1 28.67 54.25L26.47 60.47A29 29 0 0 1 19.74 58.28L21.61 51.96A22.5 22.5 0 0 1 16.23 48.' +
  '05L10.79 51.78A29 29 0 0 1 6.64 46.06L11.86 42.04A22.5 22.5 0 0 1 9.81 35.71L3.22 35.53A29 29 0 0 1 3.22 28.47' +
  'L9.81 28.29A22.5 22.5 0 0 1 11.86 21.96L6.64 17.94A29 29 0 0 1 10.79 12.22L16.23 15.95A22.5 22.5 0 0 1 21.61 1' +
  '2.04L19.74 5.72A29 29 0 0 1 26.47 3.53L28.67 9.75A22.5 22.5 0 0 1 32 9.5V16.5A15.5 15.5 0 0 0 32 47.5Z';

/** El logo, sin fondo: el engranaje en su color y las ondas en el del texto. */
export const Logo = ({ size = 24 }: { size?: number }) => (
  <svg className="logo" viewBox="2 2 60 60" width={size} height={size} aria-hidden>
    <path className="gear" d={GEAR} />
    <circle cx="32" cy="32" r="5.5" fill="currentColor" />
    <path
      d="M40.93 20.57A14.5 14.5 0 0 1 40.93 43.43M45.98 11.27A25 25 0 0 1 45.98 52.73"
      fill="none"
      stroke="currentColor"
      strokeWidth="5.5"
      strokeLinecap="round"
    />
  </svg>
);
