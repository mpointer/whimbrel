// The summary as headings and bullets (docs/ui-redesign/screens/note.md). New summaries come back as Markdown: a short heading per
// topic, bullets and nested bullets under it. A summary written before that is one paragraph and is drawn as it always was; this is
// used only when the text has structure (`summaryIsStructured`). Model text is untrusted, so this is the safe renderer the recap
// uses (react-markdown builds React elements and never emits raw HTML), with the same narrow set of elements: paragraphs, bold,
// italics, lists, headings, links as words, line breaks. A topic heading sits under the section's own heading (h3), so it is h4.

import { type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import { t } from "../../l10n";
import { recapComponents } from "../../today/redesign/RecapMarkdown";

const ALLOWED = ["p", "strong", "em", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "a", "br", "img"];

const topic = ({ children }: { children?: ReactNode }) => <h4 className="th-fin-topic">{children}</h4>;

const components = { ...recapComponents(), h1: topic, h2: topic, h3: topic, h4: topic, h5: topic, h6: topic };

export function SummaryMarkdown({ text, ai }: { text: string; ai: boolean }) {
  return (
    <div className="w-note-block th-fin-md" data-author={ai ? "whimbrel" : "you"}>
      {ai ? <span className="w-visually-hidden">{t("Written by Whimbrel")}{". "}</span> : null}
      <div className="th-fin-md-body">
        <ReactMarkdown allowedElements={ALLOWED} unwrapDisallowed components={components}>
          {text}
        </ReactMarkdown>
      </div>
    </div>
  );
}
