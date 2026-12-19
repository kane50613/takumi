import { describe, expect, test } from "bun:test";
import {
  createContext,
  use,
  useContext,
  useId,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { fromJsx } from "../../src/jsx";

describe("hook resolution through the installed dispatcher", () => {
  test("resolves state, memo, ref, reducer, and store hooks", async () => {
    const Component = () => {
      const [count] = useState(() => 3);
      const doubled = useMemo(() => count * 2, [count]);
      const ref = useRef("ref");
      const [word] = useReducer((state: string) => state, "reduced");
      const stored = useSyncExternalStore(
        () => () => {},
        () => "client",
        () => "server",
      );

      return (
        <p>
          {count} {doubled} {ref.current} {word} {stored}
        </p>
      );
    };

    expect(await fromJsx(<Component />)).toEqual([
      {
        tagName: "p",
        attributes: {},
        children: ["3", " ", "6", " ", "ref", " ", "reduced", " ", "server"],
      },
    ]);
  });

  test("useId is deterministic per render", async () => {
    const Component = () => {
      const first = useId();
      const second = useId();

      return (
        <p>
          {first} {second}
        </p>
      );
    };

    const [a, b] = await Promise.all([fromJsx(<Component />), fromJsx(<Component />)]);

    expect(a).toEqual([{ tagName: "p", attributes: {}, children: [":t0-0:", " ", ":t0-1:"] }]);
    expect(a).toEqual(b);
  });

  test("useId is stable across use() replays", async () => {
    const pending = new Promise<string>((resolve) => setTimeout(() => resolve("late"), 1));
    const Component = () => {
      const id = useId();

      return (
        <p>
          {id} {use(pending)}
        </p>
      );
    };

    expect(await fromJsx(<Component />)).toEqual([
      { tagName: "p", attributes: {}, children: [":t0-0:", " ", "late"] },
    ]);
  });

  test("use() suspends on a pending promise and replays", async () => {
    const value = Promise.resolve("resolved");
    const Component = () => <p>{use(value)}</p>;

    expect(await fromJsx(<Component />)).toEqual([
      { tagName: "p", attributes: {}, children: ["resolved"] },
    ]);
  });

  test("useContext reads nested provider values natively", async () => {
    const Greeting = createContext("default");

    const Inner = () => <p>{useContext(Greeting)}</p>;

    const tree = await fromJsx(
      <div>
        <Inner />
        <Greeting.Provider value="outer">
          <Inner />
          <Greeting.Provider value="inner">
            <Inner />
          </Greeting.Provider>
        </Greeting.Provider>
      </div>,
    );

    expect(tree).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [
          { tagName: "p", attributes: {}, children: ["default"] },
          { tagName: "p", attributes: {}, children: ["outer"] },
          { tagName: "p", attributes: {}, children: ["inner"] },
        ],
      },
    ]);
  });

  test("consumer render prop receives the provided value", async () => {
    const Greeting = createContext("default");

    const tree = await fromJsx(
      <Greeting.Provider value="provided">
        <Greeting.Consumer>{(value) => <p>{value}</p>}</Greeting.Consumer>
      </Greeting.Provider>,
    );

    expect(tree).toEqual([{ tagName: "p", attributes: {}, children: ["provided"] }]);
  });

  test("hooks and context compose across component boundaries", async () => {
    const Theme = createContext("light");

    const Label = ({ suffix }: { suffix: string }) => {
      const theme = use(Theme);
      const label = useMemo(() => `${theme}-${suffix}`, [theme, suffix]);

      return <p tw="font-bold">{label}</p>;
    };

    const tree = await fromJsx(
      <Theme.Provider value="dark">
        <Label suffix="mode" />
      </Theme.Provider>,
    );

    expect(tree).toEqual([
      { tagName: "p", attributes: { tw: "font-bold" }, children: ["dark-mode"] },
    ]);
  });
});
