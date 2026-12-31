import { version } from '../../../../package.json';
import type { MacDropApi, LogEntry, UpdateProgressInfo, UpdateStateInfo } from '../vite-env';
import * as tauriCore from '@tauri-apps/api/core';
import * as tauriEvent from '@tauri-apps/api/event';

// Checks if running inside Tauri webview
export const isTauri = (): boolean => {
  return typeof window !== 'undefined' && ('__TAURI_INTERNALS__' in window || '__TAURI__' in window);
};

const DEFAULT_CONFIG = {
  deviceName: 'MacDrop Device',
  port: 52520,
  targetFolder: '',
  theme: 'dark',
  autoStart: false,
  discoveryMode: 'all',
  autoAcceptPaired: true,
  enableRemoteTransfer: true,
  upnpEnabled: false,
  pairedDevices: []
};

const DEFAULT_STATUS = {
  isDiscoverable: true,
  activeTransfers: 0,
  ip: '127.0.0.1',
  port: 52520,
  deviceName: 'MacDrop'
};

export function initTauriBridge(): void {
  const invokeTauri = async (cmd: string, args?: Record<string, any>, fallback?: any) => {
    if (tauriCore?.invoke) {
      try {
        return await tauriCore.invoke(cmd, args);
      } catch (err) {
        console.warn(`[Bridge] invoke('${cmd}') failed:`, err);
        return fallback;
      }
    }
    return fallback;
  };

  const bridgeApi: MacDropApi = {
    platform: typeof navigator !== 'undefined' && navigator.userAgent.includes('Mac') ? 'darwin' : 'win32',
    version,

    getConfig: async () => {
      const cfg = await invokeTauri('get_config', undefined, null);
      return cfg || DEFAULT_CONFIG;
    },

    saveConfig: async (config) => {
      return await tauriCore.invoke('save_config', { config });
    },

    selectFolder: async () => {
      return (await invokeTauri('select_folder', undefined, '')) || '';
    },

    openFolder: async () => {
      return (await invokeTauri('open_folder', undefined, false)) ?? false;
    },

    openFile: async (filename: string) => {
      return (await invokeTauri('open_file', { filename }, false)) ?? false;
    },

    getStatus: async () => {
      const status = await invokeTauri('get_status', undefined, null);
      return status || DEFAULT_STATUS;
    },

    getPathForFile: (file: any) => {
      return file?.path || file?.name || '';
    },

    sendDroppedFiles: async (filePaths, targetDeviceId) => {
      return await tauriCore.invoke('send_dropped_files', { filePaths, targetDeviceId });
    },

    pickAndSendFiles: async (targetDeviceId) => {
      return await invokeTauri('pick_and_send_files', { targetDeviceId }, false);
    },

    pickAndSendFolder: async (targetDeviceId) => {
      return await invokeTauri('pick_and_send_folder', { targetDeviceId }, false);
    },

    cancelTransfer: async () => {
      return await invokeTauri('cancel_transfer', undefined, false);
    },

    respondPairingRequest: async (requestId, approved) => {
      return await invokeTauri('respond_pairing_request', { requestId, approved }, false);
    },

    onPairingRequired: (callback) => {
      const subscription = tauriEvent.listen<string>('pairing-required', ({ payload }) => callback(payload));
      return () => { void subscription.then((unsubscribe) => unsubscribe()); };
    },

    onPairingRequest: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('pairing-request', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    updateDeviceName: async (deviceId, newName) => {
      return await invokeTauri('update_device_name', { deviceId, newName }, false);
    },

    removeDevice: async (deviceId) => {
      return await invokeTauri('remove_device', { deviceId }, false);
    },

    toggleDeviceReceive: async (deviceId, enabled) => {
      return await invokeTauri('toggle_device_receive', { deviceId, enabled }, false);
    },

    getDeviceHistory: async (deviceId) => {
      return (await invokeTauri('get_device_history', { deviceId }, [])) || [];
    },

    toggleAutostart: async (enable) => {
      return await invokeTauri('toggle_autostart', { enable }, false);
    },

    minimizeWindow: () => {
      invokeTauri('minimize_window');
    },

    maximizeWindow: () => {
      invokeTauri('maximize_window');
    },

    fillWindow: () => {
      invokeTauri('fill_window');
    },

    closeWindow: () => {
      invokeTauri('close_window');
    },

    resizeWindow: (width, height) => {
      invokeTauri('resize_window', { width, height });
    },

    startDragging: () => {
      invokeTauri('start_dragging');
    },

    pairDevice: async (input) => {
      try {
        return await tauriCore.invoke<Awaited<ReturnType<MacDropApi['pairDevice']>>>('pair_device', { input });
      } catch (err) {
        return { success: false, error: err instanceof Error ? err.message : String(err) };
      }
    },

    unpairDevice: async (deviceId) => {
      return await invokeTauri('unpair_device', { deviceId }, false);
    },

    getDiscoveredPeers: async () => {
      const raw = (await invokeTauri('get_discovered_peers', undefined, [])) || [];
      return (Array.isArray(raw) ? raw : []).map((p: any) => ({
        ...p,
        deviceId: p.deviceId || p.id || '',
        deviceName: p.deviceName || p.name || 'Устройство',
        id: p.id || p.deviceId || '',
        name: p.name || p.deviceName || 'Устройство',
      }));
    },

    scanNearbyPeers: async () => {
      const raw = (await invokeTauri('scan_nearby_peers', undefined, [])) || [];
      return (Array.isArray(raw) ? raw : []).map((p: any) => ({
        ...p,
        deviceId: p.deviceId || p.id || '',
        deviceName: p.deviceName || p.name || 'Устройство',
        id: p.id || p.deviceId || '',
        name: p.name || p.deviceName || 'Устройство',
      }));
    },

    onPeersUpdate: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('peers-update', (event: any) => {
          const raw = event.payload || [];
          const normalized = (Array.isArray(raw) ? raw : []).map((p: any) => ({
            ...p,
            deviceId: p.deviceId || p.id || '',
            deviceName: p.deviceName || p.name || 'Устройство',
            id: p.id || p.deviceId || '',
            name: p.name || p.deviceName || 'Устройство',
          }));
          callback(normalized);
        }).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onStatusUpdate: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('status-update', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onProgressUpdate: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('progress-update', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    setUpnpEnabled: (enable) => tauriCore.invoke('set_upnp_enabled', { enable }),
    getUpnpStatus: async () => {
      return await invokeTauri('get_upnp_status', undefined, { enabled: false, active: false });
    },

    checkForUpdates: async () => {
      return await tauriCore.invoke('check_for_updates');
    },

    installUpdate: async () => {
      await invokeTauri('install_update');
    },

    getUpdateStatus: async () => {
      return (await invokeTauri('get_update_status', undefined, { status: 'idle' })) || { status: 'idle' };
    },

    onUpdateAvailable: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('update-available', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onUpdateDownloaded: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('update-downloaded', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onUpdateStatus: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('update-status', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onUpdateProgress: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('update-download-progress', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    getMobileShareInfo: async () => {
      return await tauriCore.invoke('get_mobile_share_info');
    },

    regenerateMobileToken: async () => {
      return await tauriCore.invoke('regenerate_mobile_token');
    },

    getLogs: async () => {
      return (await invokeTauri('get_logs', undefined, [])) || [];
    },

    clearLogs: async () => {
      return await invokeTauri('clear_logs', undefined, false);
    },

    openLogsFolder: async () => {
      return await invokeTauri('open_logs_folder', undefined, false);
    },

    onLogEntry: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('new-log-entry', (event: any) => callback(event.payload)).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onLogsCleared: (callback) => {
      if (tauriEvent?.listen) {
        let unlistenFn: (() => void) | null = null;
        let disposed = false;
        tauriEvent.listen('logs-cleared', () => callback()).then((fn: any) => {
          if (disposed) fn();
          else unlistenFn = fn;
        }).catch(console.error);
        return () => { disposed = true; unlistenFn?.(); };
      }
      return () => {};
    },

    onDragDrop: (callback) => {
      if (isTauri()) {
        let unlistenFn: (() => void) | null = null;
        let isDisposed = false;

        import('@tauri-apps/api/webview')
          .then(({ getCurrentWebview }) => {
            if (isDisposed) return;
            return getCurrentWebview().onDragDropEvent((event) => {
              if (!isDisposed) {
                callback(event.payload);
              }
            });
          })
          .then((unlisten) => {
            if (isDisposed) {
              if (unlisten) unlisten();
            } else {
              unlistenFn = unlisten || null;
            }
          })
          .catch((err) => {
            console.warn('[Bridge] onDragDropEvent registration failed:', err);
          });

        return () => {
          isDisposed = true;
          if (unlistenFn) {
            unlistenFn();
            unlistenFn = null;
          }
        };
      }
      return () => {};
    }
  };

  window.macdrop = bridgeApi;
}

// Automatically initialize immediately on import
initTauriBridge();
