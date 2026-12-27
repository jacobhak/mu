Draws a Mermaid diagram in the conversation. Use it when a structure, flow, sequence, state machine, or data model is clearer as a picture than prose. You get back a one-line summary (or a parse error to fix), so state conclusions in your reply and do not repeat the Mermaid source.
<instruction>
- `source`: valid Mermaid source (flowchart, sequenceDiagram, stateDiagram-v2, classDiagram, erDiagram, gantt, mindmap, pie, gitGraph, timeline, kanban, packet, architecture-beta, block-beta, C4Context).
- Keep labels concise and avoid HTML tags (`<br/>`, `<b>`) or custom CSS: desktop and mobile paint diagrams natively from vector primitives, and terminals draw Unicode box art.
- Set `title` when more than one diagram is shown or when the diagram needs a heading.
- For numeric plots and trends, use `chart` instead.
</instruction>
