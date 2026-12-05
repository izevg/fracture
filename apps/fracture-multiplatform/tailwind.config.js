/** Neo-Vortex palette — CSS vars preferred; RGB fallbacks enable slash alpha utilities */
const neoColor = (token, fallbackRgb) =>
  `rgb(var(--${token}-rgb, ${fallbackRgb}) / <alpha-value>)`;

const neoColors = {
  surface: neoColor("neo-surface", "19 19 21"),
  "surface-dim": neoColor("neo-surface-dim", "19 19 21"),
  "surface-bright": neoColor("neo-surface-bright", "57 57 59"),
  "surface-container-lowest": neoColor("neo-surface-container-lowest", "14 14 16"),
  "surface-container-low": neoColor("neo-surface-container-low", "28 27 29"),
  "surface-container": neoColor("neo-surface-container", "32 31 33"),
  "surface-container-high": neoColor("neo-surface-container-high", "42 42 44"),
  "surface-container-highest": neoColor("neo-surface-container-highest", "53 52 55"),
  "surface-variant": neoColor("neo-surface-variant", "53 52 55"),
  "surface-tint": neoColor("neo-surface-tint", "160 216 0"),
  "on-surface": neoColor("neo-on-surface", "229 225 228"),
  "on-surface-variant": neoColor("neo-on-surface-variant", "194 202 173"),
  "on-background": neoColor("neo-on-background", "229 225 228"),
  "inverse-surface": neoColor("neo-inverse-surface", "229 225 228"),
  "inverse-on-surface": neoColor("neo-inverse-on-surface", "49 48 50"),
  outline: neoColor("neo-outline", "140 148 121"),
  "outline-variant": neoColor("neo-outline-variant", "67 73 51"),
  "on-primary": neoColor("neo-on-primary", "37 54 0"),
  "primary-container": neoColor("neo-primary-container", "183 247 0"),
  "on-primary-container": neoColor("neo-on-primary-container", "20 31 0"),
  "inverse-primary": neoColor("neo-inverse-primary", "75 103 0"),
  "primary-fixed": neoColor("neo-primary-fixed", "183 247 0"),
  "primary-fixed-dim": neoColor("neo-primary-fixed-dim", "160 216 0"),
  "on-primary-fixed": neoColor("neo-on-primary-fixed", "20 31 0"),
  "on-primary-fixed-variant": neoColor("neo-on-primary-fixed-variant", "55 78 0"),
  "on-secondary": neoColor("neo-on-secondary", "16 0 169"),
  "secondary-container": neoColor("neo-secondary-container", "49 49 192"),
  "on-secondary-container": neoColor("neo-on-secondary-container", "225 224 255"),
  "secondary-fixed": neoColor("neo-secondary-fixed", "225 224 255"),
  "secondary-fixed-dim": neoColor("neo-secondary-fixed-dim", "192 193 255"),
  "on-secondary-fixed": neoColor("neo-on-secondary-fixed", "7 0 108"),
  "on-secondary-fixed-variant": neoColor("neo-on-secondary-fixed-variant", "47 46 190"),
  tertiary: neoColor("neo-tertiary", "255 255 255"),
  "on-tertiary": neoColor("neo-on-tertiary", "0 54 58"),
  "tertiary-container": neoColor("neo-tertiary-container", "125 244 255"),
  "on-tertiary-container": neoColor("neo-on-tertiary-container", "0 32 34"),
  "tertiary-fixed": neoColor("neo-tertiary-fixed", "125 244 255"),
  "tertiary-fixed-dim": neoColor("neo-tertiary-fixed-dim", "0 219 233"),
  "on-tertiary-fixed": neoColor("neo-on-tertiary-fixed", "0 32 34"),
  "on-tertiary-fixed-variant": neoColor("neo-on-tertiary-fixed-variant", "0 79 84"),
  error: neoColor("neo-error", "255 180 171"),
  "on-error": neoColor("neo-on-error", "105 0 5"),
  "error-container": neoColor("neo-error-container", "147 0 10"),
  "on-error-container": neoColor("neo-on-error-container", "255 218 214"),
};

/** @type {import('tailwindcss').Config} */
export default {
  darkMode: ["class"],
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        // shadcn semantic tokens — color variables from index.css
        background: "var(--background)",
        foreground: "var(--foreground)",
        card: {
          DEFAULT: "var(--card)",
          foreground: "var(--card-foreground)",
        },
        primary: {
          DEFAULT: "var(--primary)",
          foreground: "var(--primary-foreground)",
        },
        secondary: {
          DEFAULT: "var(--secondary)",
          foreground: "var(--secondary-foreground)",
        },
        muted: {
          DEFAULT: "var(--muted)",
          foreground: "var(--muted-foreground)",
        },
        accent: {
          DEFAULT: "var(--accent)",
          foreground: "var(--accent-foreground)",
        },
        destructive: {
          DEFAULT: "var(--destructive)",
          foreground: "var(--destructive-foreground)",
        },
        border: "var(--border)",
        input: "var(--input)",
        ring: "var(--ring)",
        // Neo-Vortex Material tokens
        ...neoColors,
      },
      fontFamily: {
        headline: ["Space Grotesk Variable", "Space Grotesk", "sans-serif"],
        body: ["Geist Variable", "Geist", "sans-serif"],
        code: ["JetBrains Mono Variable", "JetBrains Mono", "monospace"],
        label: ["JetBrains Mono Variable", "JetBrains Mono", "monospace"],
        display: ["Space Grotesk Variable", "Space Grotesk", "sans-serif"],
        "headline-lg": ["Space Grotesk Variable", "Space Grotesk", "sans-serif"],
        "headline-lg-mobile": ["Space Grotesk Variable", "Space Grotesk", "sans-serif"],
        "body-md": ["Geist Variable", "Geist", "sans-serif"],
        "code-sm": ["JetBrains Mono Variable", "JetBrains Mono", "monospace"],
        "label-caps": ["JetBrains Mono Variable", "JetBrains Mono", "monospace"],
      },
      fontSize: {
        display: [
          "48px",
          {
            lineHeight: "52px",
            letterSpacing: "-0.02em",
            fontWeight: "700",
          },
        ],
        "display-mobile": ["32px", { lineHeight: "38px", fontWeight: "700", letterSpacing: "-0.02em" }],
        "headline-sm": ["18px", { lineHeight: "24px", fontWeight: "600" }],
        "body-sm": ["13px", { lineHeight: "19px", fontWeight: "400" }],
        "headline-lg": [
          "32px",
          {
            lineHeight: "38px",
            fontWeight: "600",
          },
        ],
        "headline-lg-mobile": [
          "22px",
          {
            lineHeight: "28px",
            fontWeight: "600",
          },
        ],
        "body-md": [
          "15px",
          {
            lineHeight: "23px",
            fontWeight: "400",
          },
        ],
        "code-sm": [
          "13px",
          {
            lineHeight: "18px",
            fontWeight: "500",
          },
        ],
        "label-caps": [
          "11px",
          {
            lineHeight: "14px",
            letterSpacing: "0.1em",
            fontWeight: "700",
          },
        ],
      },
      spacing: {
        unit: "4px",
        "container-padding": "24px",
        "stack-gap": "16px",
        "grid-gutter": "20px",
      },
      borderRadius: {
        sm: "4px",
        DEFAULT: "6px",
        md: "8px",
        lg: "12px",
        xl: "16px",
        full: "9999px",
      },
      backdropBlur: { md: "12px" },
      transitionDuration: {
        press: "var(--neo-motion-press)",
        hover: "var(--neo-motion-hover)",
        tab: "var(--neo-motion-tab)",
        sheet: "var(--neo-motion-sheet)",
        200: "200ms",
        300: "300ms",
        500: "500ms",
        700: "700ms",
      },
      transitionTimingFunction: {
        emil: "var(--neo-ease-emil)",
        sheet: "var(--neo-ease-sheet)",
        "ease-out": "cubic-bezier(0.22, 1, 0.36, 1)",
        linear: "linear",
      },
      keyframes: {
        "neo-pulse-glow": {
          "0%, 100%": { opacity: "1" },
          "50%": { opacity: "0.82" },
        },
        "neo-ping-ring": {
          "0%": {
            transform: "scale(1)",
            opacity: "0.4",
          },
          "75%, 100%": {
            transform: "scale(1.6)",
            opacity: "0",
          },
        },
        "neo-topology-dash": {
          from: { opacity: "0.72" },
          to: { opacity: "1" },
        },
        "neo-connecting-dot-bounce": {
          "0%, 100%": { transform: "translateY(0)" },
          "50%": { transform: "translateY(-4px)" },
        },
        "neo-status-pulse": {
          "0%, 100%": { opacity: "1" },
          "50%": { opacity: "0.55" },
        },
        "neo-wizard-progress-glow": {
          "0%, 100%": { opacity: "1" },
          "50%": { opacity: "0.85" },
        },
        "neo-verified-pulse": {
          "0%, 100%": { opacity: "1" },
          "50%": { opacity: "0.45" },
        },
        "neo-log-line-enter": {
          from: { opacity: "0", transform: "translateY(-4px)" },
          to: { opacity: "1", transform: "translateY(0)" },
        },
      },
      animation: {
        "neo-pulse-glow":
          "neo-pulse-glow 240ms var(--neo-ease-emil) 1",
        "neo-ping-ring":
          "neo-ping-ring 1.5s var(--neo-ease-emil) 1",
        "neo-topology-dash": "neo-topology-dash 240ms var(--neo-ease-emil) 1",
        "neo-connecting-dot":
          "neo-connecting-dot-bounce 1s cubic-bezier(0.4, 0, 0.6, 1) infinite",
        "neo-status-pulse":
          "neo-status-pulse 240ms var(--neo-ease-emil) 1",
        "neo-wizard-progress-glow":
          "neo-wizard-progress-glow 240ms var(--neo-ease-emil) 1",
        "neo-verified-pulse":
          "neo-verified-pulse 240ms var(--neo-ease-emil) 1",
        "neo-log-line-enter": "neo-log-line-enter var(--neo-motion-tab) var(--neo-ease-emil) forwards",
      },
    },
  },
};
