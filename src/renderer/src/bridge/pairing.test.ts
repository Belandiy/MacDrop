import { expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { initTauriBridge } from './index';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

it('shows the pairing error returned by Tauri', async () => {
  vi.stubGlobal('__TAURI_INTERNALS__', {});
  try {
    initTauriBridge();
    vi.mocked(invoke).mockRejectedValueOnce('No route to host');
    expect(await window.macdrop!.pairDevice('PC-1234')).toEqual({
      success: false, error: 'No route to host'
    });
  } finally {
    vi.unstubAllGlobals();
  }
});
