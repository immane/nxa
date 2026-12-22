import MarkdownIt from "markdown-it";

const markdown = new MarkdownIt({
  html: false,
  linkify: true,
  breaks: false,
});

const renderToken = (tokens, index, options, env, self) => self.renderToken(tokens, index, options);
const linkOpen = markdown.renderer.rules.link_open ?? renderToken;
markdown.renderer.rules.link_open = (tokens, index, options, env, self) => {
  tokens[index].attrSet("target", "_blank");
  tokens[index].attrSet("rel", "noopener noreferrer");
  return linkOpen(tokens, index, options, env, self);
};

/** Render Markdown without allowing raw HTML or executable link schemes. */
export function renderMarkdown(source) {
  return markdown.render(String(source ?? ""));
}
