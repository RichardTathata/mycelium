# The Mycelium brand

The brand is precise and evidence-first: ink on paper, straight hairlines, a mono display face, and one line that
grows. Everything is engineered except the thread, which branches where something is missing and has no centre,
which is what the library does. Colour carries meaning in the diagrams, so the chrome stays ink on paper.

| File | What it is |
|---|---|
| [`tokens.css`](tokens.css) | Every chrome token as a CSS custom property, light and dark, and the three font stacks |
| [`mark.svg`](mark.svg) | The full mark: ink strokes and the accent tip, each with its dark-scheme colour |
| [`favicon.svg`](favicon.svg) | The 16 px cut: one branch, ink only, with its own dark-scheme rule |

## Type

| Role | Face | Where |
|---|---|---|
| Display | Martian Mono 500; semi-condensed (87.5% width) below 560 px | The wordmark, page titles and section headings |
| Body | IBM Plex Sans 400, 600 for emphasis | Running text, navigation, captions |
| Code and evidence | IBM Plex Mono 400 / 500 | Code, commands, rule ids, `PASS:` lines, labels |

The display face is mono because the product's evidence is mono: rule ids, `PASS:` lines, receipts and recorded runs,
which the pages quote rather than paraphrase. The body face stays plain so long pages read easily. Display text sets
at weight 500 with tracking −0.01em. The wordmark is `mycelium`, lowercase, with the mark at 1.05 em beside it, a
third of an em from the word. Body text is never smaller than 11 px.

On screens narrower than 560 CSS px, the display face sets at its semi-condensed width (`font-stretch: 87.5%`,
the `--brand-display-width` token), so long titles wrap in fewer lines; wider screens use the normal width. It is the
same family and weight, so the wordmark and headings keep their shape.

The three families are on Google Fonts:

```html
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Martian+Mono:wdth,wght@87.5..100,400..600&family=IBM+Plex+Sans:ital,wght@0,400;0,500;0,600;1,400&family=IBM+Plex+Mono:wght@400;500&display=swap">
```

Each stack in `tokens.css` falls back to a system face, so a page without the web fonts still reads.

## Colour

The neutrals lean slightly toward olive (OKLCH hue 116–129°, chroma at most 0.025), so the page reads as one material
rather than a stock grey. Every token is prefixed `--brand-`.

| Token | Light | Dark | Use |
|---|---|---|---|
| `paper` | `#f4f5f0` | `#11130f` | Page background |
| `surface` | `#e9ebe3` | `#1a1d17` | Code blocks, hover fills |
| `raised` | `#fafbf7` | `#171a13` | Cards and figures above the paper |
| `line` | `#cdd1c4` | `#2e3329` | Every rule and border |
| `ink` | `#191b16` | `#e3e6dc` | Text, the mark, primary buttons |
| `muted` | `#53584c` | `#9da394` | Secondary text |
| `thread` | `#8a9080` | `#5e6556` | Link underlines and the hero thread's quiet strokes; never text |
| `accent` | `#7f7e3b` | `#bcbc83` | The four uses below; never text |
| `on-ink` | `#f4f5f0` | `#11130f` | Text on an ink fill |
| `focus` | = `accent` | = `accent` | The 2 px focus ring |

### The accent

The accent is olive, OKLCH L 0.58 / C 0.09 / h 108° in light mode and L 0.78 / C 0.075 / h 108° in dark: a dull
khaki, not a lime. Light enough in light mode to read apart from ink at a glance (4.1:1 against ink), it still meets
the 3:1 floor for a graphical element on every light neutral. It sits 33° from the diagrams' Layer II amber in light
mode (28° in dark) and 40° from Layer III green, at about half their chroma, so it never reads as a layer. It is never
used for text. It has four uses and no others:

1. the mark's growing tip;
2. the hero thread's tip;
3. the current-page marker in the navigation;
4. the focus ring.

Links are ink with a `thread` underline that darkens to ink on hover. Buttons are ink or paper.

### Contrast

WCAG 2 contrast ratios, computed from the hex values above:

| Pair | Light | Dark |
|---|---|---|
| `ink` on `paper` | 15.8:1 | 14.8:1 |
| `ink` on `surface` | 14.4:1 | 13.5:1 |
| `muted` on `paper` | 6.7:1 | 7.2:1 |
| `muted` on `surface` | 6.1:1 | 6.6:1 |
| `accent` on `paper` | 3.9:1 | 9.5:1 |
| `accent` on `surface` | 3.5:1 | 8.7:1 |
| `accent` against `ink` | 4.1:1 | 1.6:1 |
| `on-ink` on `ink` | 15.8:1 | 14.8:1 |
| `thread` on `paper` | 3.0:1 | 3.1:1 |
| `line` on `paper` | 1.4:1 | 1.4:1 |

`accent` and `thread` are graphical: each meets the 3:1 floor for non-text marks, and neither is used for text. `line` is a hairline that separates;
nothing depends on seeing it.

## The diagram colours stay out of the chrome

The diagrams' colours carry meaning: Layer I blue, Layer II amber, Layer III green, capabilities violet, companions
teal, the gateway grey, audit magenta and refusal red. They are defined with the diagrams, as their own tokens, and
the chrome never reads them: no header, link, button, rule or admonition takes a diagram colour. A diagram may use the
chrome's neutrals for its ground and text.

## The mark

The mark is one continuous stroke that branches twice and has no centre: no dots, no hubs, nothing the eye reads as a
node, so it never competes with the diagrams' node glyphs. It is always ink; from 24 px up, the main thread's leading
end is the accent, the growing tip. At 16 px the favicon is a separate cut with one branch and a 2-unit stroke, ink
only.

`mark.svg` and `favicon.svg` follow the viewer's system colour scheme through `prefers-color-scheme`. Inlined in a
page, the mark's strokes can take the page's tokens instead.

## The thread

The thread appears in three places:

- the mark;
- the home hero, where it grows in once on load, branch by branch, ending in the tip, and never loops; with reduced
  motion it is drawn still;
- once under a chapter's title, as a short ink thread.

It never appears:

- as a background, grid, texture or pattern;
- inside a diagram, which uses its own glyphs and edges;
- more than once per screen, besides the mark in the header;
- as roots, leaves or fungi.

Every other rule, divider and border is a straight hairline in `line`.

## Open points

- Test the longest real page titles at 360 px with the semi-condensed width. If third-level headings still wrap
  badly in Martian Mono, set them in the body face.
- Check the olive tip's visibility in light mode on real screens, at its lightened value.
- Refine the mark's curves in a later pass.
