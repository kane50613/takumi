import type { ReactNode } from "react";
import {
  componentRenderer,
  isFragmentLike,
  isFunctionComponent,
  isReactMemo,
  type ReactElementLike,
} from "./utils";

/**
 * A server-semantics hooks dispatcher installed around component calls, as
 * https://github.com/FormidableLabs/react-ssr-prepass does.
 */

// React 19 and 18 internals keys; both shapes are feature-detected below.
const CLIENT_INTERNALS = "__CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE";
const SECRET_INTERNALS = "__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED";

export interface RenderEnv {
  contexts: ReadonlyMap<unknown, unknown>;
  ids: { current: number };
}

interface DispatcherSlot {
  get(): unknown;
  set(value: unknown): void;
}

interface TrackedThenable extends PromiseLike<unknown> {
  status?: string;
  value?: unknown;
  reason?: unknown;
}

let slotPromise: Promise<DispatcherSlot | null> | undefined;

export function getProperty(object: unknown, key: string): unknown {
  return typeof object === "object" && object !== null && key in object
    ? (object as Record<string, unknown>)[key]
    : undefined;
}

export function getElementChildren(element: ReactElementLike): ReactNode | undefined {
  return getProperty(element.props, "children") as ReactNode | undefined;
}

function isThenable(value: unknown): value is TrackedThenable {
  return (
    typeof value === "object" &&
    value !== null &&
    "then" in value &&
    typeof value.then === "function"
  );
}

function resolveSlot(react: unknown): DispatcherSlot | null {
  const client = getProperty(react, CLIENT_INTERNALS);
  if (typeof client === "object" && client !== null && "H" in client) {
    return propertySlot(client, "H");
  }

  const dispatcherRef = getProperty(getProperty(react, SECRET_INTERNALS), "ReactCurrentDispatcher");
  if (typeof dispatcherRef === "object" && dispatcherRef !== null && "current" in dispatcherRef) {
    return propertySlot(dispatcherRef, "current");
  }

  return null;
}

function propertySlot<K extends string>(holder: Record<K, unknown>, key: K): DispatcherSlot {
  return {
    get: () => holder[key],
    set: (value) => {
      holder[key] = value;
    },
  };
}

function getSlot(): Promise<DispatcherSlot | null> {
  slotPromise ??= import("react")
    .then((module) => resolveSlot(module.default ?? module))
    .catch(() => null);

  return slotPromise;
}

function readContext(env: RenderEnv, context: unknown): unknown {
  return env.contexts.has(context)
    ? env.contexts.get(context)
    : getProperty(context, "_currentValue");
}

const REACT_PROVIDER_TYPE = Symbol.for("react.provider");
const REACT_CONSUMER_TYPE = Symbol.for("react.consumer");
const REACT_CONTEXT_TYPE = Symbol.for("react.context");

/** What an element renders in its own place, and the contexts that sees. */
interface Expansion {
  children: ReactNode | ReactElementLike;
  contexts: RenderEnv["contexts"];
}

/**
 * What `element` renders when it is a component, a context, a `memo`, or a fragment; `undefined`
 * for an element with a tag.
 */
export function expandElement(element: ReactElementLike, env: RenderEnv): Expansion | undefined {
  const { type } = element;

  if (typeof type === "string") {
    return undefined;
  }

  const { contexts } = env;
  const context = enterContext(element, env);

  if (context) {
    return context;
  }

  const render = componentRenderer(type);

  if (render) {
    return { children: callWithDispatcher(render, element.props, env), contexts };
  }

  if (isReactMemo(type)) {
    return { children: { ...element, type: type.type }, contexts };
  }

  return isFragmentLike(element) ? { children: getElementChildren(element), contexts } : undefined;
}

/**
 * What a context provider or consumer renders; `undefined` for another element. A `react.context`
 * type is a provider on React 19 and a consumer on 18, told apart by its render-prop children.
 */
function enterContext(element: ReactElementLike, env: RenderEnv): Expansion | undefined {
  const { type } = element;
  const tag = getProperty(type, "$$typeof");
  if (tag !== REACT_PROVIDER_TYPE && tag !== REACT_CONSUMER_TYPE && tag !== REACT_CONTEXT_TYPE) {
    return;
  }

  const children = getElementChildren(element);
  const context = tag === REACT_CONTEXT_TYPE ? type : (getProperty(type, "_context") ?? type);
  const { contexts } = env;

  if (tag !== REACT_PROVIDER_TYPE && isFunctionComponent(children)) {
    return { children: children(readContext(env, context)), contexts };
  }

  if (tag === REACT_CONSUMER_TYPE) {
    return { children, contexts };
  }

  return {
    children,
    contexts: new Map(contexts).set(context, getProperty(element.props, "value")),
  };
}

const noop = () => {};

function createDispatcher(env: RenderEnv, callId: number): Record<string, unknown> {
  const read = (context: unknown) => readContext(env, context);

  // Fresh per dispatcher, so a `use()` replay hands out the same IDs; callId
  // keeps them unique across components sharing the traversal counter.
  let localId = 0;

  return {
    readContext: read,
    useContext: read,
    use: (usable: unknown): unknown => {
      if (isThenable(usable)) {
        if (usable.status === "fulfilled") return usable.value;
        if (usable.status === "rejected") throw usable.reason;
        throw usable;
      }

      return read(usable);
    },
    useState: (initial: unknown) => [typeof initial === "function" ? initial() : initial, noop],
    useReducer: (_reducer: unknown, initialArg: unknown, init?: (arg: unknown) => unknown) => [
      init ? init(initialArg) : initialArg,
      noop,
    ],
    useMemo: (factory: () => unknown) => factory(),
    useCallback: (callback: unknown) => callback,
    useRef: (initial: unknown) => ({ current: initial }),
    useEffect: noop,
    useLayoutEffect: noop,
    useInsertionEffect: noop,
    useImperativeHandle: noop,
    useDebugValue: noop,
    useDeferredValue: (value: unknown) => value,
    useTransition: () => [false, noop],
    useOptimistic: (state: unknown) => [state, noop],
    useActionState: (_action: unknown, initial: unknown) => [initial, noop, false],
    useSyncExternalStore: (
      _subscribe: unknown,
      getSnapshot: () => unknown,
      getServerSnapshot?: () => unknown,
    ) => (getServerSnapshot ?? getSnapshot)(),
    useId: () => `:t${callId}-${localId++}:`,
    useCacheRefresh: () => noop,
    useHostTransitionStatus: () => ({ pending: false, data: null, method: null, action: null }),
  };
}

// Bounds `use()` replays; a component creating a fresh promise every render
// would otherwise replay forever (React warns on the same pattern).
const MAX_THENABLE_REPLAYS = 64;

/** Calls a function component under the dispatcher, replaying it while `use()` suspends. */
async function callWithDispatcher(
  component: (props: unknown) => ReactNode,
  props: unknown,
  env: RenderEnv,
): Promise<Awaited<ReactNode>> {
  const slot = await getSlot();
  if (!slot) return component(props);

  const callId = env.ids.current++;

  for (let replays = 0; ; replays++) {
    const previous = slot.get();
    slot.set(createDispatcher(env, callId));

    let thrown: unknown;
    try {
      return component(props);
    } catch (error) {
      thrown = error;
    } finally {
      slot.set(previous);
    }

    if (!isThenable(thrown) || replays >= MAX_THENABLE_REPLAYS) throw thrown;

    await settleThenable(thrown);
  }
}

// Stamps resolution onto the thenable (React's own convention) so the replayed
// `use()` can read it synchronously.
async function settleThenable(thenable: TrackedThenable): Promise<void> {
  try {
    thenable.value = await thenable;
    thenable.status = "fulfilled";
  } catch (reason) {
    thenable.reason = reason;
    thenable.status = "rejected";
  }
}
