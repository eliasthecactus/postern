import { Component, type ReactNode } from "react";
import { Button } from "./kit";

type Props = { children: ReactNode; what: string; onReset?: () => void };

/** Keeps a mistake in one part of the window from taking the rest, and every open session, with it. */
export class Boundary extends Component<Props, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    const reset = () => {
      this.props.onReset?.();
      this.setState({ error: null });
    };
    return (
      <div className="overlay">
        <div className="card" role="alert">
          <h2>{this.props.what} ran into a problem</h2>
          <p className="message selectable">{String(error.message || error)}</p>
          <div className="row">
            <Button onClick={reset}>Try again</Button>
          </div>
        </div>
      </div>
    );
  }
}
