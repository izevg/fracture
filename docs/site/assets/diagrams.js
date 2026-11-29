if (typeof window.mermaid !== "undefined") {
  window.mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "dark",
    fontFamily: "system-ui, sans-serif",
  });
  window.mermaid.run({ querySelector: ".mermaid", suppressErrors: true });
}
