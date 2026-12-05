const secretAssignment = /((?:\b|")(?:[\w-]*(?:token|secret|password)|api[_-]?key|authorization)\b"?\s*[:=]\s*)(?:"(?:\\.|[^"\\])*"|'[^']*'|(?:(?:bearer|basic)\s+)?[^\s&,;<>]+|$)/gi;
const credential = /\b(?:bearer|basic)\s+[\w.+/=-]+/gi;
const url = /\b[a-z][a-z\d+.-]*:\/\/[^\s<>"']+/gi;
const uuid = /\b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\b/gi;
const jwt = /\beyJ[\w-]+\.[\w-]+\.[\w-]+\b/g;

export function redactLogText(text: string): string {
  return text
    .replace(url, "[URL скрыт]")
    .replace(secretAssignment, "$1[скрыто]")
    .replace(credential, "[секрет скрыт]")
    .replace(uuid, "[UUID скрыт]")
    .replace(jwt, "[токен скрыт]");
}
