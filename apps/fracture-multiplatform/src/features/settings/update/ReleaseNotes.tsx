import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

import { openExternalUrl } from "@/shared/ipc/tauri";

function externalUrl(href: string | undefined): string | undefined {
  if (!href) return undefined;
  try {
    const url = new URL(href);
    if (url.protocol === "https:" && !url.username && !url.password) {
      return url.href;
    }
  } catch {
    // Relative and malformed URLs have no external destination here.
  }
  return undefined;
}

const components: Components = {
  a({ children, href }) {
    const url = externalUrl(href);
    return url ? (
      <button
        type="button"
        role="link"
        className="neo-focus-ring inline min-h-11 text-start text-tertiary-fixed underline"
        onClick={() => {
          void openExternalUrl(url).catch((error: unknown) => {
            console.warn("[fracture] opening release notes link failed", error);
          });
        }}
      >
        {children}
      </button>
    ) : children;
  },
  img: ({ alt }) => alt,
  h1: ({ children }) => <h4>{children}</h4>,
  h2: ({ children }) => <h4>{children}</h4>,
  h3: ({ children }) => <h5>{children}</h5>,
  h4: ({ children }) => <h6>{children}</h6>,
  h5: ({ children }) => <h6>{children}</h6>,
  h6: ({ children }) => <h6>{children}</h6>,
  table: ({ children }) => <div className="overflow-x-auto"><table>{children}</table></div>,
};

export function ReleaseNotes({ notes }: { notes: string }) {
  return (
    <div className="wrap-anywhere space-y-3 text-sm leading-relaxed text-on-surface-variant
      [&_blockquote]:border-s-2 [&_blockquote]:border-outline [&_blockquote]:ps-3
      [&_code]:font-mono [&_code]:text-on-surface [&_pre]:overflow-x-auto
      [&_pre]:rounded-md [&_pre]:bg-surface-container-lowest [&_pre]:p-3
      [&_h4]:font-display [&_h4]:text-base [&_h4]:font-semibold [&_h4]:text-on-surface
      [&_h5]:font-semibold [&_h5]:text-on-surface [&_h6]:font-semibold [&_h6]:text-on-surface
      [&_ol]:list-decimal [&_ol]:ps-5 [&_ul]:list-disc [&_ul]:ps-5
      [&_td]:border [&_td]:px-2 [&_th]:border [&_th]:px-2">
      <Markdown skipHtml remarkPlugins={[remarkGfm]} components={components}>{notes}</Markdown>
    </div>
  );
}
