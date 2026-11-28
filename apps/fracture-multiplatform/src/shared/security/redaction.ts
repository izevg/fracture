function maskToken(value: string, head = 4, tail = 3): string {
  if (value.length <= head + tail) {
    return "скрыто";
  }
  return `${value.slice(0, head)}…${value.slice(value.length - tail)}`;
}

function maskHost(host: string): string {
  if (!host) {
    return "скрыто";
  }
  const [hostname, port] = host.split(":");
  const masked = maskToken(hostname, 3, 3);
  return port ? `${masked}:${port}` : masked;
}

export function redactSubscriptionUrl(url: string | null | undefined): string {
  const raw = url?.trim() ?? "";
  if (!raw) {
    return "URL подписки";
  }

  try {
    const parsed = new URL(raw);
    const query = parsed.search ? "?<скрыто>" : "";
    return `${parsed.protocol}//${maskHost(parsed.host)}${parsed.pathname}${query}`;
  } catch {
    return maskToken(raw, 6, 4);
  }
}
