/** The parts of Apache's client library that are used here. */
declare module "guacamole-common-js" {
  type Stream = { index: number };
  type MouseState = object;
  class Display {
    getElement(): HTMLElement;
    getWidth(): number;
    getHeight(): number;
    scale(factor: number): void;
    showCursor(shown: boolean): void;
    onresize: ((width: number, height: number) => void) | null;
    oncursor: ((image: HTMLCanvasElement, x: number, y: number) => void) | null;
  }
  class Tunnel {
    connect(data?: string): void;
    disconnect(): void;
    sendMessage(...elements: unknown[]): void;
    setState(state: number): void;
    oninstruction: ((opcode: string, args: string[]) => void) | null;
    static State: { CONNECTING: number; OPEN: number; CLOSED: number };
  }
  class Client {
    constructor(tunnel: Tunnel);
    connect(data?: string): void;
    disconnect(): void;
    getDisplay(): Display;
    sendSize(width: number, height: number): void;
    sendKeyEvent(pressed: 0 | 1, keysym: number): void;
    sendMouseState(state: MouseState, applyDisplayScale?: boolean): void;
    createClipboardStream(type: string): Stream;
    createArgumentValueStream(type: string, name: string): Stream;
    onclipboard: ((stream: Stream, type: string) => void) | null;
    onrequired: ((parameters: string[]) => void) | null;
  }
  class Parser {
    receive(packet: string): void;
    oninstruction: ((opcode: string, args: string[]) => void) | null;
    static toInstruction(elements: unknown[]): string;
  }
  class Mouse {
    constructor(element: HTMLElement);
    setCursor(image: HTMLCanvasElement, x: number, y: number): boolean;
    onEach(types: string[], listener: (event: { state: MouseState }) => void): void;
  }
  class Keyboard {
    constructor(element: HTMLElement);
    onkeydown: ((keysym: number) => boolean | undefined) | null;
    onkeyup: ((keysym: number) => void) | null;
    reset(): void;
  }
  class StringReader {
    constructor(stream: Stream);
    ontext: ((text: string) => void) | null;
    onend: (() => void) | null;
  }
  class StringWriter {
    constructor(stream: Stream);
    sendText(text: string): void;
    sendEnd(): void;
  }
  const Guacamole: {
    Client: typeof Client;
    Tunnel: typeof Tunnel;
    Parser: typeof Parser;
    Mouse: typeof Mouse;
    Keyboard: typeof Keyboard;
    StringReader: typeof StringReader;
    StringWriter: typeof StringWriter;
  };
  export default Guacamole;
}
