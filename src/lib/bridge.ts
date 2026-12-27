// The way to the engine: Tauri commands in the app, HTTP and WebSockets in a browser during development.

import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ApiError, OpenRequest, SessionEvent } from "./types";

export type SessionHandlers = {
  onBytes: (bytes: Uint8Array<ArrayBuffer>) => void;
  onEvent: (event: SessionEvent) => void;
};

export type SessionLink = { id: string; send: (bytes: Uint8Array<ArrayBuffer>) => void; close: () => void };

type Bridge = {
  call: (method: string, params: unknown) => Promise<any>;
  open: (request: OpenRequest, handlers: SessionHandlers) => Promise<SessionLink>;
  listen: (handler: (event: string, payload: any) => void) => Promise<void>;
};

export const inApp = isTauri();

const app: Bridge = {
  call: (method, params) => invoke("rpc", { method, params }),
  async open(request, handlers) {
    const channel = new Channel<ArrayBuffer | SessionEvent>();
    channel.onmessage = (message) => {
      if (message instanceof ArrayBuffer) handlers.onBytes(new Uint8Array(message));
      else handlers.onEvent(message);
    };
    const id = await invoke<string>("session_open", { request, channel });
    // Each send waits for the one before it, so keystrokes cannot overtake each other.
    let queue: Promise<unknown> = Promise.resolve();
    return {
      id,
      send(bytes) {
        queue = queue.then(() => invoke("session_send", bytes, { headers: { session: id } })).catch(() => {});
      },
      close: () => void call("session.close", { id }).catch(() => {}),
    };
  },
  async listen(handler) {
    await listen<{ event: string; payload: unknown }>("core", (e) => handler(e.payload.event, e.payload.payload));
  },
};

function development(): Bridge {
  const query = new URLSearchParams(location.search);
  const token = encodeURIComponent(query.get("token") ?? "dev");
  return {
    async call(method, params) {
      // Vite passes /bridge on to the engine, so everything stays on one origin.
      const response = await fetch(`/bridge/rpc/${method}?token=${token}`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(params ?? {}),
      });
      const body = await response.json();
      if (!response.ok) throw body;
      return body;
    },
    open(request, handlers) {
      return new Promise((resolve, reject) => {
        const socket = new WebSocket(`ws://${location.host}/bridge/session?token=${token}`);
        socket.binaryType = "arraybuffer";
        socket.onopen = () => socket.send(JSON.stringify(request));
        socket.onerror = () => reject({ code: "network", message: "The development bridge is not running." });
        socket.onmessage = ({ data }) => {
          if (typeof data !== "string") return handlers.onBytes(new Uint8Array(data));
          const message = JSON.parse(data);
          if (message.type === "error") return reject(message.error);
          if (message.type !== "opened") return handlers.onEvent(message);
          resolve({
            id: message.id,
            send: (bytes) => socket.readyState === WebSocket.OPEN && socket.send(bytes),
            close: () => socket.close(),
          });
        };
      });
    },
    listen(handler) {
      return new Promise((resolve) => {
        const socket = new WebSocket(`ws://${location.host}/bridge/events?token=${token}`);
        socket.onopen = () => resolve();
        socket.onmessage = ({ data }) => {
          const { event, payload } = JSON.parse(data);
          handler(event, payload);
        };
      });
    },
  };
}

const bridge = inApp || import.meta.env.PROD ? app : development();

export const call = <T = any>(method: string, params: Record<string, unknown> = {}): Promise<T> =>
  bridge.call(method, params);
export const openSession = bridge.open;
export const listenToEngine = bridge.listen;

export function errorOf(e: unknown): ApiError {
  if (e && typeof e === "object" && "message" in e)
    return { code: "code" in e ? String(e.code) : "internal", message: String(e.message) };
  return { code: "internal", message: String(e) };
}
