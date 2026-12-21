Present images or illustrated Markdown reports in the conversation without asking for a response. Mobile and desktop show previews; terminals get a text fallback. Use this for deliverables, not intermediate work. Use `read` to inspect a file yourself, `ask` for a decision, and `chart` for numeric series. State your conclusions without repeating the artifact.
<instruction>
- `items`: up to 8, each `{title, path, caption?}`. `title` is at most 80 characters and `caption` at most 240. `path` is a png, jpeg, gif or webp image (up to 5 MB and 40 megapixels), or a Markdown file (`.md`, up to 1 MB).
- The files are copied when you call. Later edits do not change what the user sees; present again to update.
- A report may embed pictures with relative paths next to the file (`![label](chart.png)`): at most 6 per report and 12 per call. Put each picture in a plain paragraph: one inside a link, heading, list, quote, table or emphasis is not shown. Pictures that are external (`http:`, `data:`, …), absolute, unreadable or outside what you may read are not shown either, and the result says so. Raw HTML, scripts and links that load anything are never run.
- Reading follows the same permissions as `read`, symlinks included: a picture outside the project may need approval, so present it as its own item.
- Design for a phone-width preview. Preserve screenshot proportions and send alternatives as separate items. For new figures, prefer 4:5 to 16:9, a 1000–2400 px long edge, high contrast and labels at least 3% of the figure width tall. Split dense diagrams. Put long text in a report.
- Check what the picture or report says before presenting it: the data must come from tool results or the user.
</instruction>
