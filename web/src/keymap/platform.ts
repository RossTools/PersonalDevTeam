/** True on macOS (and iPadOS with a keyboard, which reports itself as a Mac). */
export function isMac(): boolean {
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = nav.userAgentData?.platform || nav.platform || '';
  return /mac/i.test(platform);
}
