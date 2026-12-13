import { describe, expect, test } from "bun:test";
import { Component, memo, PureComponent } from "react";
import { fromJsx } from "../../src/jsx";

class Greeting extends Component<{ name: string }> {
  override render() {
    return <div>Hello {this.props.name}</div>;
  }
}

class Badge extends PureComponent<{ label?: string }, { shown: string }> {
  static defaultProps = { label: "new" };

  override state = { shown: "" };

  static getDerivedStateFromProps(props: { label?: string }) {
    return { shown: props.label?.toUpperCase() ?? "" };
  }

  override render() {
    return <span>{this.state.shown}</span>;
  }
}

class Dot extends Component {
  override render() {
    return <circle cx="5" cy="5" r="5" />;
  }
}

describe("class components", () => {
  test("a class component renders through its render method", async () => {
    expect(await fromJsx(<Greeting name="Takumi" />)).toEqual([
      { tag: "div", attrs: {}, children: ["Hello ", "Takumi"] },
    ]);
  });

  test("default props and derived state apply before render, as React mounts them", async () => {
    expect(await fromJsx(<Badge />)).toEqual([{ tag: "span", attrs: {}, children: ["NEW"] }]);
  });

  test("a memoized class component renders", async () => {
    const Memoized = memo(Greeting);
    expect(await fromJsx(<Memoized name="memo" />)).toEqual([
      { tag: "div", attrs: {}, children: ["Hello ", "memo"] },
    ]);
  });

  test("a class component inside an svg becomes its elements", async () => {
    const svg = (
      <svg xmlns="http://www.w3.org/2000/svg">
        <Dot />
      </svg>
    );

    expect(await fromJsx(svg)).toEqual([
      {
        tag: "svg",
        attrs: { xmlns: "http://www.w3.org/2000/svg" },
        children: [{ tag: "circle", attrs: { cx: "5", cy: "5", r: "5" }, children: [] }],
      },
    ]);
  });
});
