import React, { useMemo } from 'react';

interface JavaCodeViewProps {
  code: string;
  startLine?: number;
  highlightLine?: number | null;
}

const JAVA_KEYWORDS = new Set([
  'package', 'import', 'public', 'private', 'protected', 'class', 'interface', 'record', 'enum',
  'extends', 'implements', 'permits', 'sealed', 'non-sealed', 'abstract', 'final', 'static',
  'synchronized', 'volatile', 'transient', 'native', 'default', 'void', 'boolean', 'byte',
  'short', 'int', 'long', 'char', 'float', 'double', 'if', 'else', 'for', 'while', 'do',
  'switch', 'case', 'break', 'continue', 'return', 'throw', 'throws', 'try', 'catch', 'finally',
  'new', 'this', 'super', 'instanceof', 'var', 'true', 'false', 'null',
]);

function highlightJavaLine(line: string): React.ReactNode[] {
  const nodes: React.ReactNode[] = [];
  const tokenRe =
    /(\/\/.*$|\/\*.*?\*\/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|@[A-Za-z_][A-Za-z0-9_]*|\b[A-Za-z_][A-Za-z0-9_]*\b|\b\d+(?:\.\d+)?[lLfFdD]?\b)/g;
  let last = 0;
  let match: RegExpExecArray | null;
  let idx = 0;

  while ((match = tokenRe.exec(line)) !== null) {
    if (match.index > last) {
      nodes.push(line.slice(last, match.index));
    }
    const tok = match[0];
    let cls = '';
    if (tok.startsWith('//') || tok.startsWith('/*')) {
      cls = 'text-zinc-500 italic';
    } else if (tok.startsWith('"') || tok.startsWith("'")) {
      cls = 'text-amber-300';
    } else if (tok.startsWith('@')) {
      cls = 'text-sky-400';
    } else if (/^\d/.test(tok)) {
      cls = 'text-violet-300';
    } else if (JAVA_KEYWORDS.has(tok)) {
      cls = 'text-emerald-400 font-medium';
    } else if (/^[A-Z]/.test(tok)) {
      cls = 'text-cyan-200';
    }

    if (cls) {
      nodes.push(
        <span key={idx++} className={cls}>
          {tok}
        </span>,
      );
    } else {
      nodes.push(tok);
    }
    last = match.index + tok.length;
  }

  if (last < line.length) {
    nodes.push(line.slice(last));
  }
  return nodes;
}

export function JavaCodeView({ code, startLine = 1, highlightLine }: JavaCodeViewProps) {
  const lines = useMemo(() => code.split('\n'), [code]);

  return (
    <div className="font-mono text-xs leading-5 overflow-x-auto bg-zinc-950">
      <table className="w-full border-collapse">
        <tbody>
          {lines.map((line, i) => {
            const lineNo = startLine + i;
            const isHighlighted = highlightLine === lineNo;
            return (
              <tr
                key={lineNo}
                className={
                  isHighlighted
                    ? 'bg-emerald-500/15 border-l-2 border-emerald-400'
                    : 'hover:bg-zinc-900/60'
                }
              >
                <td className="select-none text-right pr-3 pl-3 text-zinc-600 w-12 align-top border-r border-zinc-800/80">
                  {lineNo}
                </td>
                <td className="pl-3 pr-4 whitespace-pre text-zinc-200">
                  {highlightJavaLine(line)}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
