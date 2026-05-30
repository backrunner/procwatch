export type ReleaseChannel = "stable" | "beta" | "alpha";

export function releaseChannel(version: string): ReleaseChannel {
  if (version.includes("-alpha.")) return "alpha";
  if (version.includes("-beta.")) return "beta";
  return "stable";
}

export function normalizeChannel(value: string): ReleaseChannel {
  if (value === "latest" || value === "stable") return "stable";
  if (value === "beta" || value === "alpha") return value;
  throw new Error(`unsupported Procwatch channel: ${value}`);
}

export function assertChannelMatchesVersion(
  explicitChannel: string | undefined,
  version: string
): ReleaseChannel {
  const actual = releaseChannel(version);
  if (!explicitChannel) return actual;

  const expected = normalizeChannel(explicitChannel);
  if (expected !== actual) {
    throw new Error(
      `channel ${explicitChannel} does not match procwatch@${version}`
    );
  }
  return actual;
}
