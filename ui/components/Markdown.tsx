import type { ReactNode } from "react";

function inline(text: string, keyPrefix: string): ReactNode[] {
  const out: ReactNode[] = [];
  const re = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let last = 0;
  let match: RegExpExecArray | null;
  let i = 0;
  while ((match = re.exec(text))) {
    if (match.index > last) out.push(text.slice(last, match.index));
    const tok = match[0];
    if (tok.startsWith("**")) {
      out.push(
        <strong key={`${keyPrefix}-b${i++}`} className="font-semibold text-ink">
          {tok.slice(2, -2)}
        </strong>,
      );
    } else {
      out.push(
        <code
          key={`${keyPrefix}-c${i++}`}
          className="rounded-md bg-canvas px-1.5 py-0.5 font-mono text-[0.85em] text-accent-ink"
        >
          {tok.slice(1, -1)}
        </code>,
      );
    }
    last = match.index + tok.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** Minimal markdown renderer: headings, bullets, paragraphs, **bold**, `code`. */
export function Markdown({ text, className = "" }: { text: string; className?: string }) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let bullets: string[] = [];
  let para: string[] = [];
  const flushPara = () => {
    if (para.length === 0) return;
    blocks.push(
      <p key={`p${blocks.length}`} className="leading-relaxed">
        {inline(para.join(" "), `p${blocks.length}`)}
      </p>,
    );
    para = [];
  };
  const flushBullets = () => {
    if (bullets.length === 0) return;
    blocks.push(
      <ul key={`ul${blocks.length}`} className="ml-4 list-disc space-y-1 leading-relaxed">
        {bullets.map((b, idx) => (
          <li key={idx}>{inline(b, `ul${blocks.length}-${idx}`)}</li>
        ))}
      </ul>,
    );
    bullets = [];
  };
  for (const raw of lines) {
    const line = raw.trimEnd();
    if (/^#{1,6}\s+/.test(line)) {
      flushPara();
      flushBullets();
      const content = line.replace(/^#{1,6}\s+/, "");
      blocks.push(
        <p key={`h${blocks.length}`} className="pt-1 text-sm font-semibold text-ink">
          {inline(content, `h${blocks.length}`)}
        </p>,
      );
    } else if (/^\s*[-*]\s+/.test(line)) {
      flushPara();
      bullets.push(line.replace(/^\s*[-*]\s+/, ""));
    } else if (line.trim() === "") {
      flushPara();
      flushBullets();
    } else {
      flushBullets();
      para.push(line.trim());
    }
  }
  flushPara();
  flushBullets();
  return <div className={`space-y-2 text-sm text-ink-2 ${className}`}>{blocks}</div>;
}
