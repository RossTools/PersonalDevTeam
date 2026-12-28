import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), 'utf8');
const tokens = read('./tokens.css');

/** `--pdt-*` declarations in the first `{…}` block after `marker`. */
function block(marker: string): Map<string, string> {
  const start = tokens.indexOf(marker);
  expect(start, marker).toBeGreaterThanOrEqual(0);
  // The media query nests one more level; take the innermost block that holds declarations.
  let open = tokens.indexOf('{', start);
  const nested = tokens.indexOf('{', open + 1);
  const close = tokens.indexOf('}', open);
  if (nested !== -1 && nested < close) open = nested;
  const body = tokens.slice(open + 1, tokens.indexOf('}', open));
  return new Map([...body.matchAll(/(--pdt-[\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}

describe('tokens.css', () => {
  it('writes the dark palette the same way in both places', () => {
    const system = block('@media (prefers-color-scheme: dark)');
    const picked = block(":root[data-theme='dark']");
    expect(system.size).toBeGreaterThan(20);
    expect(Object.fromEntries(picked)).toEqual(Object.fromEntries(system));
  });

  it('gives every themed light token a dark value', () => {
    const light = block(':root {');
    const dark = block(":root[data-theme='dark']");
    const themeless = /^--pdt-(z-|control-|duration|ease|radius|gutter|font-)/;
    const missing = [...light.keys()].filter((k) => !themeless.test(k) && !dark.has(k));
    expect(missing).toEqual([]);
  });

  it('defines every token index.css uses', () => {
    const used = new Set([...read('../src/index.css').matchAll(/var\((--pdt-[\w-]+)\)/g)].map((m) => m[1]));
    const defined = block(':root {');
    expect([...used].filter((t) => !defined.has(t))).toEqual([]);
  });
});

/** WCAG contrast ratio of two `#rrggbb` colours. */
function contrast(a: string, b: string): number {
  const luminance = (hex: string) => {
    const [r, g, bl] = [1, 3, 5].map((i) => {
      const c = parseInt(hex.slice(i, i + 2), 16) / 255;
      return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
  };
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

describe('light contrast (PDT-249)', () => {
  const light = block(':root {');
  const get = (t: string) => {
    const v = light.get(t);
    expect(v, t).toMatch(/^#[0-9a-f]{6}$/i);
    return v!;
  };

  it.each(['--pdt-bg', '--pdt-surface', '--pdt-surface-2'])('muted text passes AA (4.5:1) on %s', (bg) => {
    expect(contrast(get('--pdt-muted'), get(bg))).toBeGreaterThanOrEqual(4.5);
  });

  it('control edges stand out from the surface (2.3:1; the softer setting, below 3:1 on purpose)', () => {
    expect(contrast(get('--pdt-input'), get('--pdt-surface'))).toBeGreaterThanOrEqual(2.3);
  });
});

describe('dark mode keeps its look (PDT-249)', () => {
  const dark = block(":root[data-theme='dark']");

  it('draws control edges in the border colour and cards without a shadow', () => {
    expect(dark.get('--pdt-input')).toBe(dark.get('--pdt-border'));
    expect(dark.get('--pdt-shadow-card')).toBe('none');
  });
});

describe('muted text contrast in dark (PDT-841)', () => {
  const dark = block(":root[data-theme='dark']");
  it.each(['--pdt-bg', '--pdt-surface', '--pdt-surface-2'])('muted text passes AA (4.5:1) on %s', (bg) => {
    expect(contrast(dark.get('--pdt-muted')!, dark.get(bg)!)).toBeGreaterThanOrEqual(4.5);
  });
});

describe('unread dot contrast (PDT-841)', () => {
  // UnseenDot (bg-link) is often the only sign of something unseen: 3:1 on every surface a row sits on, hovered
  // (surface-2) and selected (accent-soft) included (WCAG 1.4.11).
  const surfaces = ['--pdt-bg', '--pdt-surface', '--pdt-surface-2', '--pdt-accent-soft'];
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const get = (t: string) => {
      const v = palette.get(t);
      expect(v, `${theme} ${t}`).toMatch(/^#[0-9a-f]{6}$/i);
      return v!;
    };
    it.each(surfaces)(`${theme}: the dot passes 3:1 on %s`, (bg) => {
      expect(contrast(get('--pdt-link'), get(bg))).toBeGreaterThanOrEqual(3);
    });
  }
});

describe('focus ring contrast (PDT-447)', () => {
  // Opaque, so it can be contrast-checked as is; 3:1 against every surface it is drawn on (WCAG 1.4.11, 2.4.11).
  const surfaces = ['--pdt-bg', '--pdt-surface', '--pdt-surface-2', '--pdt-accent-soft'];
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const get = (t: string) => {
      const v = palette.get(t);
      expect(v, `${theme} ${t}`).toMatch(/^#[0-9a-f]{6}$/i);
      return v!;
    };
    it.each(surfaces)(`${theme}: the ring passes 3:1 on %s`, (bg) => {
      expect(contrast(get('--pdt-ring'), get(bg))).toBeGreaterThanOrEqual(3);
    });
  }
});

describe('accent and status text contrast (PDT-449)', () => {
  // Text on a soft fill is checked against the fill laid over each surface it sits on (badges, the danger button).
  const surfaces = ['--pdt-bg', '--pdt-surface', '--pdt-surface-2'];
  const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const toHex = (c: number[]) => `#${c.map((v) => Math.round(v).toString(16).padStart(2, '0')).join('')}`;
  /** An `rgba(r, g, b, a)` fill laid over an opaque `#rrggbb`. */
  const over = (fill: string, under: string) => {
    const m = fill.match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/);
    expect(m, fill).not.toBeNull();
    const [r, g, b, a] = m!.slice(1).map(Number);
    return toHex([r, g, b].map((c, i) => c * a + rgb(under)[i] * (1 - a)));
  };
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const get = (t: string) => {
      const v = palette.get(t);
      expect(v, `${theme} ${t}`).toBeDefined();
      return v!;
    };
    it.each([...surfaces, '--pdt-accent-soft'])(`${theme}: link text passes AA (4.5:1) on %s`, (bg) => {
      expect(contrast(get('--pdt-link'), get(bg))).toBeGreaterThanOrEqual(4.5);
    });
    for (const status of ['running', 'waiting', 'failed']) {
      it.each(surfaces)(`${theme}: ${status} text passes AA on %s and on its soft fill there`, (bg) => {
        const fg = get(`--pdt-${status}`);
        expect(contrast(fg, get(bg))).toBeGreaterThanOrEqual(4.5);
        expect(contrast(fg, over(get(`--pdt-${status}-soft`), get(bg)))).toBeGreaterThanOrEqual(4.5);
      });
    }
  }
});

describe('switch contrast (PDT-578)', () => {
  // An off switch is a control: its track 3:1 on every surface it sits on (WCAG 1.4.11), and its thumb 3:1 on the
  // track and on the accent it slides over when on.
  const surfaces = ['--pdt-bg', '--pdt-surface', '--pdt-surface-2'];
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const get = (t: string) => {
      const v = palette.get(t);
      expect(v, `${theme} ${t}`).toMatch(/^#[0-9a-f]{6}$/i);
      return v!;
    };
    it.each(surfaces)(`${theme}: the off track passes 3:1 on %s`, (bg) => {
      expect(contrast(get('--pdt-switch-off'), get(bg))).toBeGreaterThanOrEqual(3);
    });
    it.each(['--pdt-switch-off', '--pdt-accent'])(`${theme}: the thumb passes 3:1 on %s`, (track) => {
      expect(contrast(get('--pdt-switch-thumb'), get(track))).toBeGreaterThanOrEqual(3);
    });
  }
});

describe('code comment contrast (PDT-764)', () => {
  // Comments are the faintest syntax colour; AA (4.5:1) on the page, the editor, every diff line and every changed-word
  // highlight they sit on, in both themes.
  const lines = ['--pdt-bg', '--pdt-surface', '--pdt-diff-add', '--pdt-diff-del'];
  const words = ['--pdt-diff-add-strong', '--pdt-diff-del-strong'];
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const get = (t: string) => {
      const v = palette.get(t);
      expect(v, `${theme} ${t}`).toBeDefined();
      return v!;
    };
    /** A token as `#rrggbb`: an `rgba(…)` one laid over what it sits on (a changed word on its line, a line on the surface). */
    const solid = (t: string): string => {
      const v = get(t);
      const m = v.match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/);
      if (!m) return v;
      const [r, g, b, a] = m.slice(1).map(Number);
      const under = solid(t.endsWith('-strong') ? t.replace('-strong', '') : '--pdt-surface');
      return `#${[r, g, b].map((c, i) => Math.round(c * a + parseInt(under.slice(1 + 2 * i, 3 + 2 * i), 16) * (1 - a)).toString(16).padStart(2, '0')).join('')}`;
    };
    it.each([...lines, ...words])(`${theme}: comments pass AA on %s`, (bg) => {
      expect(contrast(get('--pdt-code-comment'), solid(bg))).toBeGreaterThanOrEqual(4.5);
    });
  }
});

describe('checkbox and progress bar contrast (PDT-902)', () => {
  // An unticked box's edge is the control itself, and a bar is read where its fill meets the surface-2 track: both
  // 3:1 in both themes (WCAG 1.4.11). Fields keep the softer `--pdt-input` edge.
  const surfaces = ['--pdt-bg', '--pdt-surface', '--pdt-surface-2'];
  it('draws the checkbox edge and the accent bar fill with the checked tokens', () => {
    expect(read('./primitives/checkbox.tsx')).toContain('border-switch-off bg-card');
    expect(read('./ProgressBar.tsx')).toContain("accent: 'bg-link'");
  });
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const get = (t: string) => {
      const v = palette.get(t);
      expect(v, `${theme} ${t}`).toMatch(/^#[0-9a-f]{6}$/i);
      return v!;
    };
    it.each(surfaces)(`${theme}: an unticked checkbox's edge passes 3:1 on %s`, (bg) => {
      expect(contrast(get('--pdt-switch-off'), get(bg))).toBeGreaterThanOrEqual(3);
    });
    it(`${theme}: the accent bar fill passes 3:1 on its track`, () => {
      expect(contrast(get('--pdt-link'), get('--pdt-surface-2'))).toBeGreaterThanOrEqual(3);
    });
  }
});

describe('muted text in Callouts (PDT-1010)', () => {
  // A Callout is a card (surface) with its tone's soft fill laid over it; its secondary lines are muted text.
  for (const [theme, marker] of [
    ['light', ':root {'],
    ['dark', ":root[data-theme='dark']"],
  ] as const) {
    const palette = block(marker);
    const surface = palette.get('--pdt-surface')!;
    it.each(['running', 'waiting', 'failed'])(`${theme}: muted text passes AA on the %s soft fill`, (status) => {
      const m = palette.get(`--pdt-${status}-soft`)!.match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/);
      expect(m, status).not.toBeNull();
      const [r, g, b, a] = m!.slice(1).map(Number);
      const under = (i: number) => parseInt(surface.slice(1 + 2 * i, 3 + 2 * i), 16);
      const mix = [r, g, b].map((c, i) => Math.round(c * a + under(i) * (1 - a)));
      const fill = `#${mix.map((v) => v.toString(16).padStart(2, '0')).join('')}`;
      expect(contrast(palette.get('--pdt-muted')!, fill)).toBeGreaterThanOrEqual(4.5);
    });
  }
});

describe('calendar touch targets (PDT-1010)', () => {
  it('sizes day cells and the month buttons to the 44 px touch control', () => {
    const calendar = read('./primitives/calendar.tsx');
    expect(calendar).not.toMatch(/pointer-coarse:size-(?!control-touch)/);
    expect(calendar.match(/pointer-coarse:size-control-touch/g)?.length).toBeGreaterThanOrEqual(2);
  });
});
