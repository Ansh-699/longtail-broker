import type { Metadata } from "next";
import { HTML, TITLE, TOC } from "./content.ts";

export const metadata: Metadata = {
  title: "Docs · Broker",
  description: "Broker end to end: the system, a sale step by step, the program's accounts and instructions, CoinGecko usage, the services, guards, deployment and limits.",
};

/** The docs hub, docs/README.md, as built by scripts/docs-page.py: no Markdown or Mermaid runs in the browser. */
export default function DocsPage() {
  return <div className="docs">
    <h1>{TITLE}</h1>
    <p className="risk">Every sale on this site runs on Solana devnet with test tokens. This page is <code>docs/README.md</code> of the repository, with its diagrams drawn ahead of time.</p>
    <div className="docs-layout">
      <nav className="docs-toc" aria-label="On this page">
        <p className="eyebrow">On this page</p>
        <ol>
          {TOC.map(section => <li key={section.id}>
            <a href={`#${section.id}`}>{section.text}</a>
            {section.children.length > 0 && <ol>
              {section.children.map(child => <li key={child.id}><a href={`#${child.id}`}>{child.text}</a></li>)}
            </ol>}
          </li>)}
        </ol>
      </nav>
      <article className="docs-body" dangerouslySetInnerHTML={{ __html: HTML }} />
    </div>
  </div>;
}
