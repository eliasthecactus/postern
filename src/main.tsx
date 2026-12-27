import { createRoot } from "react-dom/client";
import { App } from "./App";
import { focusedView, getStore, handles, setStore, start } from "./lib/store";
import "./styles.css";

// End-to-end tests read terminals through this. It is not part of a build.
if (import.meta.env.DEV) Object.assign(window, { postern: { handles, focusedView, getStore, setStore } });

// A terminal has to know the size of its letters before the first one appears.
for (const weight of [400, 700]) void document.fonts.load(`${weight} 13px "JetBrains Mono"`).catch(() => {});

start().catch((e) => {
  document.body.textContent = `Postern could not start: ${e?.message ?? e}`;
});
createRoot(document.getElementById("root")!).render(<App />);
