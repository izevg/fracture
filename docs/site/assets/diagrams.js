if (typeof window.mermaid !== "undefined") {
  window.mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "base",
    fontFamily: "Geist, system-ui, sans-serif",
    themeVariables: {
      darkMode: true,
      background: "#131315",
      primaryColor: "#201f21",
      primaryTextColor: "#e5e1e4",
      primaryBorderColor: "#8c9479",
      secondaryColor: "#2a2a2c",
      tertiaryColor: "#1c1b1d",
      lineColor: "#c0c1ff",
      actorBkg: "#201f21",
      actorTextColor: "#e5e1e4",
      signalColor: "#c0c1ff",
      signalTextColor: "#e5e1e4",
      noteBkgColor: "#2a2a2c",
      noteTextColor: "#e5e1e4",
    },
  });
  window.mermaid.run({ querySelector: ".mermaid", suppressErrors: true });
}
