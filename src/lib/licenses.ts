// The licences of what others made and the app has in it. `scripts/licenses.ts` collects
// them into `src/licenses.json`, which has these types.

export interface Licenses {
  readonly components: readonly Component[];
  // A text by its name in `Component.texts`. Many components have the same one.
  readonly texts: Readonly<Record<string, string>>;
}

export interface Component {
  readonly name: string;
  // Not known for what is only a part of something else.
  readonly version?: string;
  // An SPDX expression, or what the authors wrote in its place.
  readonly license: string;
  // Where the source code is.
  readonly source: string;
  readonly texts: readonly string[];
}

// Two versions of a library can be in the app.
export const titleOf = ({ name, version }: Component): string =>
  version === undefined ? name : `${name} ${version}`;

// The components that have all that was typed in their name or their licence.
export function matching(components: readonly Component[], typed: string): readonly Component[] {
  const words = typed.toLowerCase().split(/\s+/).filter(Boolean);
  return components.filter((one) => {
    const text = `${titleOf(one)} ${one.license}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
}
