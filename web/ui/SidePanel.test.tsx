import { describe, expect, it, vi } from 'vitest';
import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { SIDE_PANEL_COLLAPSE, SidePanel } from './SidePanel';

function Panel({ count, onExpand = () => {}, collapsed = false }: { count?: number; onExpand?: () => void; collapsed?: boolean }) {
  const [width, setWidth] = useState(300);
  return (
    <SidePanel label="Todos" width={width} onWidthChange={setWidth} min={200} max={500} resizeLabel="Resize the todos" collapsed={collapsed}
      rail={{ icon: <svg />, label: 'Open the todos', count, onExpand }}>
      <p>The list</p>
    </SidePanel>
  );
}

describe('SidePanel', () => {
  it('resizes from its left edge: Left and dragging left widen it, Home and End go to max and min', () => {
    render(<Panel />);
    expect(screen.getByText('The list')).toBeInTheDocument();
    const sep = screen.getByRole('separator', { name: 'Resize the todos' });
    expect(sep).toHaveAttribute('aria-valuenow', '300');
    fireEvent.keyDown(sep, { key: 'ArrowLeft' });
    expect(sep).toHaveAttribute('aria-valuenow', '316');
    fireEvent.keyDown(sep, { key: 'ArrowRight' });
    expect(sep).toHaveAttribute('aria-valuenow', '300');
    fireEvent.keyDown(sep, { key: 'Home' });
    expect(sep).toHaveAttribute('aria-valuenow', '500');
    fireEvent.keyDown(sep, { key: 'End' });
    expect(sep).toHaveAttribute('aria-valuenow', '200');
    fireEvent.pointerDown(sep, { clientX: 400, pointerId: 1 });
    fireEvent.pointerMove(sep, { clientX: 350, pointerId: 1 });
    fireEvent.pointerUp(sep, { pointerId: 1 });
    expect(sep).toHaveAttribute('aria-valuenow', '250');
    expect(screen.getByRole('complementary', { name: 'Todos' })).toHaveStyle({ width: '250px' });
  });

  it('collapsed, is a rail with a capped count that opens it', () => {
    const onExpand = vi.fn();
    render(<Panel collapsed count={120} onExpand={onExpand} />);
    expect(screen.queryByText('The list')).not.toBeInTheDocument();
    const rail = screen.getByRole('button', { name: 'Open the todos' });
    expect(rail).toHaveTextContent('99+');
    expect(rail).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(rail);
    expect(onExpand).toHaveBeenCalled();
  });

  it('shows no count for none', () => {
    render(<Panel collapsed count={0} />);
    expect(screen.getByRole('button', { name: 'Open the todos' })).toHaveTextContent('');
  });

  it('keeps focus on the toggle that took its place when it opens or collapses', () => {
    function Toggle() {
      const [collapsed, setCollapsed] = useState(true);
      return (
        <SidePanel label="Todos" width={300} onWidthChange={() => {}} min={200} max={500} resizeLabel="Resize the todos" collapsed={collapsed}
          rail={{ icon: <svg />, label: 'Open the todos', onExpand: () => setCollapsed(false) }}>
          <button type="button">First</button>
          <button type="button" aria-expanded {...SIDE_PANEL_COLLAPSE} onClick={() => setCollapsed(true)}>Collapse the todos</button>
        </SidePanel>
      );
    }
    render(<Toggle />);
    const rail = screen.getByRole('button', { name: 'Open the todos' });
    rail.focus();
    fireEvent.click(rail);
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Collapse the todos' }));
    fireEvent.click(document.activeElement!);
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Open the todos' }));
  });

  it('leaves focus the user put elsewhere', () => {
    const { rerender } = render(<><input aria-label="Elsewhere" /><Panel collapsed /></>);
    screen.getByRole('textbox', { name: 'Elsewhere' }).focus();
    rerender(<><input aria-label="Elsewhere" /><Panel /></>);
    expect(document.activeElement).toBe(screen.getByRole('textbox', { name: 'Elsewhere' }));
  });
});
