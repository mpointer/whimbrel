declare module "virtual:l10n/index" {
  export const LOADERS: Record<string, () => Promise<{ default: Record<string, unknown> }>>;
}

declare module "virtual:l10n/en" {
  const slice: Record<string, unknown>;
  export default slice;
}
