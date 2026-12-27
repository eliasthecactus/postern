import type { ITheme } from "@xterm/xterm";

const scheme = (background: string, foreground: string, cursor: string, selection: string, colors: string): ITheme => {
  const c = colors.split(" ").map((hex) => `#${hex}`);
  return {
    background,
    foreground,
    cursor,
    cursorAccent: background,
    selectionBackground: selection,
    black: c[0],
    red: c[1],
    green: c[2],
    yellow: c[3],
    blue: c[4],
    magenta: c[5],
    cyan: c[6],
    white: c[7],
    brightBlack: c[8],
    brightRed: c[9],
    brightGreen: c[10],
    brightYellow: c[11],
    brightBlue: c[12],
    brightMagenta: c[13],
    brightCyan: c[14],
    brightWhite: c[15],
  };
};

export const SCHEMES: Record<string, ITheme> = {
  Postern: scheme(
    "#0e1115",
    "#d9dee6",
    "#f2a93b",
    "#f2a93b40",
    "20252d ef7564 7ccb92 e7b75a 74a9ef c08ee0 63c5c2 c9d0da 5b6677 ff9384 9be0ac ffd07f 98c2ff d8adf5 8adedb f3f6fa",
  ),
  "Postern Light": scheme(
    "#fbfbfa",
    "#262b32",
    "#a35c00",
    "#c97a0e38",
    "2b3038 b8372a 1c7f4f 966100 1f62b8 8a45ad 14787a 7a838f 5a6472 cf4a3c 24945e ad7200 2e76d2 9f57c4 1b8d90 343a43",
  ),
  "High Contrast": scheme(
    "#000000",
    "#ffffff",
    "#ffd54a",
    "#ffffff55",
    "000000 ff6b6b 5ff58a ffe35a 7db4ff ff8cff 5ff5f5 ffffff 9a9a9a ff9a9a 9affb5 fff09a b3d4ff ffb8ff a5ffff ffffff",
  ),
  "Solarized Dark": scheme(
    "#002b36",
    "#839496",
    "#93a1a1",
    "#586e7566",
    "073642 dc322f 859900 b58900 268bd2 d33682 2aa198 eee8d5 586e75 cb4b16 93a800 c89a10 4aa3e0 6c71c4 3dbab0 fdf6e3",
  ),
  "Solarized Light": scheme(
    "#fdf6e3",
    "#586e75",
    "#657b83",
    "#93a1a155",
    "073642 dc322f 859900 b58900 268bd2 d33682 2aa198 93a1a1 657b83 cb4b16 6f8000 9a7500 1d72ad 6c71c4 1f8078 002b36",
  ),
  Nord: scheme(
    "#2e3440",
    "#d8dee9",
    "#d8dee9",
    "#88c0d044",
    "3b4252 bf616a a3be8c ebcb8b 81a1c1 b48ead 88c0d0 e5e9f0 616e88 d08770 b4d09c f0d9a4 9db8d6 c9a5c2 8fbcbb eceff4",
  ),
  "Gruvbox Dark": scheme(
    "#282828",
    "#ebdbb2",
    "#ebdbb2",
    "#d6512055",
    "3c3836 cc241d 98971a d79921 458588 b16286 689d6a a89984 928374 fb4934 b8bb26 fabd2f 83a598 d3869b 8ec07c ebdbb2",
  ),
  Dracula: scheme(
    "#282a36",
    "#f8f8f2",
    "#f8f8f2",
    "#6272a466",
    "21222c ff5555 50fa7b f1fa8c bd93f9 ff79c6 8be9fd f8f8f2 6272a4 ff6e6e 69ff94 ffffa5 d6acff ff92df a4ffff ffffff",
  ),
  "Tokyo Night": scheme(
    "#1a1b26",
    "#c0caf5",
    "#c0caf5",
    "#33467c99",
    "15161e f7768e 9ece6a e0af68 7aa2f7 bb9af7 7dcfff a9b1d6 545c7e ff899d b0dd80 f0c27f 95b5ff cbb0ff 9adcff c0caf5",
  ),
};

export const schemeOf = (name: string): ITheme => SCHEMES[name] ?? SCHEMES.Postern;
