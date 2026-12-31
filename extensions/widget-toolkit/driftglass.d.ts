/** What a widget can import from "driftglass". See docs/widgets.md in the repository of Driftglass. */
declare module "driftglass" {
  // -------------------------------------------------------------- shapes

  /** Which part of some data the widget gets. Anything else in it is left out. */
  export interface Shape<T> { readonly " shape": (value: T) => T }
  type Of<S> = S extends Shape<infer T> ? T : never;

  export const number: Shape<number>;
  /** A number from 0 to 100. */
  export const percent: Shape<number>;
  export const string: Shape<string>;
  export const boolean: Shape<boolean>;
  /** Seconds or milliseconds since 1970, or text such as `2026-12-31T10:00:00Z`. You get milliseconds. */
  export const time: Shape<number>;
  export function literal<const T extends string | number | boolean>(value: T): Shape<T>;
  /** Gives `null` for what's missing. */
  export function maybe<T>(shape: Shape<T>): Shape<T | null>;
  export function listOf<T>(shape: Shape<T>): Shape<readonly T[]>;
  export function object<const F extends { readonly [name: string]: Shape<any> }>(
    fields: F,
  ): Shape<{ readonly [K in keyof F]: Of<F[K]> }>;
  /**
   * An image from the web, only in an `http.get`. The data has its address, which has to be on this site, or what goes
   * in the `{}`: `imageAt("https://example.com/icons/{}.png")`. What can't be shown is left out.
   */
  export function imageAt(address: `https://${string}`): Shape<Image>;
  /** The first one that fits. */
  export function either<A, B>(one: Shape<A>, other: Shape<B>): Shape<A | B>;

  // -------------------------------------------------------------- needs

  /** Something that a widget needs. Everything in it has to be a constant. */
  export interface Need<T> { readonly " need": T }
  /** A setting that the widget itself never gets. */
  export interface Secret { readonly " secret": true }

  /** Something that can still be on its way, or have failed. `show` handles all of those. */
  export type Data<T> =
    | { readonly state: "loading" }
    | { readonly state: "failed"; readonly error: string }
    | { readonly state: "ready"; readonly value: T };

  /** In seconds, how often to get it again. 60 if it's left out. */
  interface Every { readonly every?: number }

  /** The time, in milliseconds since 1970. `every` can be 1 / 60 for something that moves. */
  export function clock(options?: Every): Need<number>;
  export const system: {
    /** From 0 to 1. The history has the last 60 values. */
    cpu(options?: Every): Need<{ readonly now: number; readonly history: readonly number[] }>;
    memory(options?: Every): Need<{ readonly now: number; readonly history: readonly number[]; readonly text: string }>;
    /** In bytes. */
    disks(options?: Every): Need<
      readonly { readonly name: string; readonly used: number; readonly free: number; readonly total: number }[]
    >;
  };
  export const files: {
    /** A file with JSON, such as `{home}/.app/state.json`. Also with `{appdata}` or `{localappdata}`. */
    json<T>(path: string, shape: Shape<T>, options?: Every): Need<Data<T>>;
    /**
     * The newest record in files with JSON on each line. The path can have `{year}`, `{month}` and `{day}`,
     * and a `*` in the name of the file. `by` is the field with the time.
     */
    newest<T extends object>(
      path: string,
      shape: Shape<T>,
      options: Every & { readonly by: keyof T & string; /** How many to look back, up to 31. */ readonly days?: number },
    ): Need<Data<T>>;
  };
  export const http: {
    /**
     * JSON from the web, at most every 5 seconds. After the site, the address can have the names of settings in it,
     * such as `?city={city}`. So can the headers.
     */
    get<T>(
      address: `https://${string}`,
      shape: Shape<T>,
      options?: Every & { readonly headers?: { readonly [name: string]: string } },
    ): Need<Data<T>>;
    /** An image that's always at the same address, such as that of a webcam. The address and headers are as above. */
    image(
      address: `https://${string}`,
      options?: Every & { readonly headers?: { readonly [name: string]: string } },
    ): Need<Data<Image>>;
  };
  export const setting: {
    text(title: string, options?: { readonly default?: string }): Need<string>;
    number(title: string, options: { readonly default: number; readonly min?: number; readonly max?: number }): Need<number>;
    /** It's `null` until it's filled in. */
    number(title: string, options?: { readonly min?: number; readonly max?: number }): Need<number | null>;
    toggle(title: string, options?: { readonly default?: boolean }): Need<boolean>;
    /** The first one, until another one is chosen. */
    choice<const T extends readonly [string, ...string[]]>(title: string, options: T): Need<T[number]>;
    /** For a key or a password. Only an `http.get` can use it, and the widget doesn't get it. */
    secret(title: string): Secret;
  };
  /** Something that the widget remembers, up to 100 KB. */
  export interface Stored<T> { readonly value: T; set(value: T): void }
  export function storage<T>(shape: Shape<T>, initial: NoInfer<T>): Need<Stored<T>>;

  /** Something for a button, that only Driftglass can do. */
  export interface Action { readonly " action": true }
  export function link(address: `https://${string}`): Need<Action>;
  /** For any address on a site, such as `https://example.com`. */
  export function links(site: `https://${string}`): Need<(address: string) => Action>;
  export function copy(): Need<(text: string) => Action>;

  // -------------------------------------------------------------- what's shown

  export interface Element { readonly " element": true }
  export type Item = Element | null | undefined | false | readonly Item[];
  export type Color = "accent" | "good" | "warning" | "attention";
  type Gap = "none" | "small" | "default" | "medium" | "large";
  /** The space above it. */
  interface Placed { readonly gap?: Gap }

  export interface TextStyle extends Placed {
    readonly size?: "small" | "default" | "medium" | "large" | "extraLarge";
    readonly bold?: boolean;
    readonly subtle?: boolean;
    readonly color?: Color;
    readonly align?: "left" | "center" | "right";
    /** On more lines if it doesn't fit. */
    readonly wrap?: boolean;
  }
  export function text(content: string | number, style?: TextStyle): Element;
  export function title(content: string | number, style?: TextStyle): Element;
  /** Under each other. */
  export function column(...items: Item[]): Element;
  /** The same, on a lighter background. */
  export function box(...items: Item[]): Element;
  /** Next to each other, each as wide as it needs. */
  export function row(...items: Item[]): Element;
  /** In a row, for what takes the rest of the width. */
  export function fill(...items: Item[]): Element;
  export function bar(value: number, style?: Placed & { readonly max?: number; readonly color?: Color }): Element;
  /** Values from 0 to 1, the newest last. */
  export function graph(values: readonly number[], style?: Placed & { readonly color?: Color }): Element;

  /** From `import sun from "./sun.png"`, or from the web. */
  export interface Image { readonly " image": true }
  /** As large as it is, or `width` wide. */
  export function image(source: Image, style?: Placed & { readonly width?: number; readonly align?: "left" | "center" | "right" }): Element;
  /** Under each other, in a part that can be scrolled if it would be higher than `height`. */
  export function scroll(
    /** To remember how far it's scrolled. */
    name: string,
    options: Placed & { readonly height: number },
    ...items: Item[]
  ): Element;

  export function button(
    label: string,
    does: (() => void) | Action,
    style?: Placed & { readonly primary?: boolean; readonly wide?: boolean },
  ): Element;
  export function input(
    /** To tell it from other inputs. */
    name: string,
    options?: Placed & {
      /** What it starts with, and again whenever this is something else. */
      readonly value?: string;
      readonly hint?: string;
      readonly onChange?: (value: string) => void;
      readonly onEnter?: (value: string) => void;
    },
  ): Element;

  /** One of the colors, or such as `#ff8800`, with two more digits to see through it. */
  export type Paint = Color | "text" | "subtle" | `#${string}`;
  export interface Style { readonly fill?: Paint; readonly stroke?: Paint; /** Of the stroke. */ readonly width?: number }
  export type Point = readonly [x: number, y: number];
  export interface Drawing {
    readonly width: number;
    readonly height: number;
    rect(x: number, y: number, width: number, height: number, style?: Style & { readonly radius?: number }): void;
    circle(x: number, y: number, radius: number, style?: Style): void;
    /** In degrees, clockwise from the top. */
    arc(x: number, y: number, radius: number, from: number, to: number, style?: Style): void;
    line(x1: number, y1: number, x2: number, y2: number, style?: Style): void;
    path(points: readonly Point[], style?: Style & { readonly closed?: boolean }): void;
    /** `x` is its left, center or right, and `y` the middle of its height. */
    text(
      content: string | number,
      x: number,
      y: number,
      style?: { readonly fill?: Paint; readonly size?: number; readonly bold?: boolean; readonly align?: "left" | "center" | "right" },
    ): void;
    image(source: Image, x: number, y: number, width: number, height: number): void;
  }
  /** Something to draw on. It's shown as wide as there's room for. */
  export function canvas(
    options: Placed & {
      readonly width?: number;
      readonly height: number;
      readonly onPress?: (x: number, y: number) => void;
      readonly onMove?: (x: number, y: number, isDown: boolean) => void;
      /** `left`, `right`, `up`, `down`, `space`, `enter`, a letter or a digit. */
      readonly onKey?: (key: string) => void;
    },
    draw: (drawing: Drawing) => void,
  ): Element;

  export function show<T>(
    data: Data<T>,
    view: (value: T) => Item,
    options?: { readonly loading?: string | Element; readonly failed?: string | Element },
  ): Element;
  /** In the time zone and format of the user. Only for what's shown by `text` and such. */
  export function timeOf(ms: number): string;
  export function dateOf(ms: number): string;

  // -------------------------------------------------------------- the widget

  type Given<N> = { readonly [K in keyof N as N[K] extends Secret ? never : K]: N[K] extends Need<infer T> ? T : never };

  /** The default export of `widget.ts`. Everything but the view has to be a constant. */
  export function widget<const N extends { readonly [name: string]: Need<unknown> | Secret }>(widget: {
    /** Small letters, digits and hyphens. It can't change later. */
    readonly id: string;
    readonly title: string;
    readonly description: string;
    readonly version: string;
    readonly size: "small" | "wide" | "large";
    readonly needs: N;
    readonly view: (needs: Given<N>) => Item;
  }): unknown;
}

/** Images next to `widget.ts`, which become part of the widget. */
declare module "*.png" {
  import type { Image } from "driftglass";
  const image: Image;
  export default image;
}
declare module "*.jpg" {
  import type { Image } from "driftglass";
  const image: Image;
  export default image;
}
declare module "*.jpeg" {
  import type { Image } from "driftglass";
  const image: Image;
  export default image;
}
declare module "*.webp" {
  import type { Image } from "driftglass";
  const image: Image;
  export default image;
}
declare module "*.gif" {
  import type { Image } from "driftglass";
  const image: Image;
  export default image;
}

// These give `any` in plain TypeScript.
interface JSON {
  parse(text: string): unknown;
}
