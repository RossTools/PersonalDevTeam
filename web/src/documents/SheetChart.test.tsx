import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ChartView } from '../api/gen/ChartView';
import { SheetChart } from './SheetEditor';

// Chart.js and IronCalc stand in as fakes: these tests read the chart's caption, not what it draws.
vi.mock('chart.js', () => {
  class Chart {
    static register() {}
    destroy() {}
  }
  return { Chart, ArcElement: {}, BarController: {}, BarElement: {}, CategoryScale: {}, Filler: {}, Legend: {}, LineController: {}, LineElement: {}, LinearScale: {}, PieController: {}, PointElement: {}, ScatterController: {}, Title: {}, Tooltip: {} };
});
vi.mock('@ironcalc/workbook', () => ({ IronCalc: () => null, Model: class {}, init: async () => {} }));

const view = (rows: boolean, series: boolean): ChartView => ({
  sheet: 'Sheet1',
  chart: { id: 'c1', spec: { kind: 'line', data: 'A1:B10' } },
  labels: ['a'],
  series: [{ name: 'N', values: [1] }],
  cut: { rows, series },
});

describe('SheetChart', () => {
  it.each([
    [true, false, 'Showing the first 5,000 rows'],
    [false, true, 'Showing the first 50 series'],
    [true, true, 'Showing the first 5,000 rows and 50 series'],
  ])('names only the limit its data went past (rows %s, series %s)', (rows, series, caption) => {
    render(<SheetChart view={view(rows, series)} onEdit={() => {}} />);
    expect(screen.getByText(caption, { exact: true })).toBeInTheDocument();
  });

  it('says nothing when the chart draws all of its data', () => {
    render(<SheetChart view={view(false, false)} onEdit={() => {}} />);
    expect(screen.queryByText(/Showing the first/)).toBeNull();
  });
});
