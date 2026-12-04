import React from "react";

/**
 * Phân tích chuỗi tiếng Nhật có đánh dấu furigana dạng `漢字{かな}`
 * thành mảng ReactNode `<ruby>漢字<rt>かな</rt></ruby>` an toàn (chống XSS, không chèn raw HTML).
 */
export function renderFuriganaNodes(
  input: string,
  showFurigana: boolean
): React.ReactNode[] {
  const pattern = /([^\s{}]+)\{([^{}]+)\}/g;
  const nodes: React.ReactNode[] = [];
  let lastIndex = 0;
  let match: RegExpExecArray | null = pattern.exec(input);
  let keyCounter = 0;

  while (match !== null) {
    if (match.index > lastIndex) {
      nodes.push(input.slice(lastIndex, match.index));
    }
    const baseText = match[1] ?? "";
    const reading = match[2] ?? "";
    if (showFurigana) {
      nodes.push(
        <ruby key={`ruby-${keyCounter}`}>
          {baseText}
          <rp>(</rp>
          <rt>{reading}</rt>
          <rp>)</rp>
        </ruby>
      );
    } else {
      nodes.push(<span key={`plain-${keyCounter}`}>{baseText}</span>);
    }
    keyCounter += 1;
    lastIndex = pattern.lastIndex;
    match = pattern.exec(input);
  }

  if (lastIndex < input.length) {
    nodes.push(input.slice(lastIndex));
  }
  return nodes;
}

/**
 * Phân tích an toàn mảng JSON string (target_grammar_json, target_vocab_json, milestones_json).
 */
export function parseStringArrayJson(raw: string): string[] {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return parsed.filter((item): item is string => typeof item === "string");
    }
    return [];
  } catch {
    return [];
  }
}
