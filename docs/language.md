# The language

An app is one file with a `<window>`, and if needed a `<script>` and a `<style>`. Anything
not listed here is an error.

## Script

| Written as | What it is |
| --- | --- |
| `server let x = 0` | State of the app, the same for everyone. Only the server changes it |
| `client let x = 0` | State of one PC, such as what is selected |
| `server fn f(a)` | Runs on the server, written in Rust. Can be called from `client fn` and handlers |
| `client fn f(a) { ... }` | Runs on the PC at once |
| `prop x = 0` | A value a component gets from outside |
| `import Row from "std/row"` | Another `.dmfl` file, or one of `std/row`, `std/icon` and `std/empty` |

Code looks like TypeScript: `let`, `if`, `else`, `for (x of list)`, `return`, `? :`, `&&`,
`||`, `==`, templates like `` `${n} items` ``, lists and `{ a: 1 }`. Values have fields but
no methods, and only `.length` is built in. They never change in place, so set the whole
variable: `list = [...]`.

**Functions:** `contains`, `lower`, `upper`, `trim`, `startsWith`, `endsWith`, `str`, `num`,
`round`, `floor`, `min`, `max`, `join`, `slice`, `bytes` (a size to read), `plural`,
`focus(id)`, `scrollToEnd(id)`, `copy(text)` and `shell(what, value)`.

## Markup

| Written as | What it does |
| --- | --- |
| `{x + 1}` | Shows a value, in text or an attribute |
| `{#if a}...{:else if b}...{:else}...{/if}` | Shows one part or another |
| `{#each list as x, i (x.id)}...{/each}` | Repeats. The key in brackets keeps an item's state when the order changes |
| `{#each list as x (x.id) virtual 32}` | Draws only visible rows, each 32 px high |
| `bind:value={x}` | Ties a field to a `client` variable |
| `class:done={x}`, `style:width={x}` | Sets a class or a style while a value holds |
| `<slot/>` | Where a component puts what is inside it |

`<button>`, `<input>`, `<textarea>` and `<img>` do what they do in HTML. Every other element
is a box. `<textarea doc="NAME">` holds a text that several people can edit at once.
`<img src="icon:folder"/>` is a built-in icon in the colour of the text.

**Events:** `onclick`, `ondblclick`, `oncontext`, `onkey`, `oninput`, `onsubmit`, `onhover`,
`onleave`, `onscroll`, `ondrag`, `onpress`, `onshow`.

`{#if}` and `{#each}` over `client` state don't exist, because the server builds the tree. An
`{#if}` on `client` state only hides its content.

## Style

- **Selectors:** elements, `.classes`, `#ids`, several of them in a row, and `:hover`,
  `:active`, `:focus` and `:disabled`. A component's styles stay inside it.
- **Lengths:** `px`, `%` and `auto`. **Colours:** `#hex`, `rgb()`, `rgba()`, `white`, `black`,
  `transparent`, `linear-gradient()`.
- **Theme:** `--bg`, `--panel`, `--raised`, `--hover`, `--press`, `--line`, `--fg`, `--dim`,
  `--accent`, `--accent-fg`, `--select`, `--bad`.
- **Layout:** `display` (`block`, `flex`, `grid`, `none`), `flex` and its parts, `gap`,
  `justify-content`, `align-items`, `align-self`, `grid-template-columns`,
  `grid-template-rows`, `grid-column`, `width`, `height` and their `min-` and `max-`,
  `margin`, `padding`, `position`, `inset`, `top`, `right`, `bottom`, `left`, `overflow`,
  `z-index`.
- **Looks:** `color`, `background`, `border`, `border-radius`, `box-shadow`, `opacity`,
  `transform` (`translate`, `scale`), `cursor`, `pointer-events`.
- **Text:** `font-size`, `font-weight`, `font-family` (`ui`, `mono`), `font-style`,
  `line-height`, `letter-spacing`, `text-align`, `white-space`, `text-overflow`.
- **Movement:** `transition` of `opacity`, `transform` and colours.

## Limits

A call may use 4 MiB for one text, 200,000 values and a fixed amount of processor time.
