/// <reference types="vite/client" />

export interface PairedDevice {
  id: string;
  originalName: string;
  customName: string;
  ip: string;
  port: number;
  remoteIp?: string;
  remotePort?: number;
  pairedAt: string;
  lastSeen?: number;
  receiveEnabled?: boolean;
  connectionMode?: 'local' | 'remote' | 'offline';
  authToken?: string;
  platform?: string;
}

export interface MacDropApi {
  getConfig: () => Promise<any>;
  saveConfig: (config: any) => Promise<any>;
  selectFolder: () => Promise<string>;
  openFolder: () => Promise<boolean>;
  openFile?: (filename: string) => Promise<boolean>;
  getStatus: () => Promise<any>;
  getPathForFile: (file: any) => string;
  sendDroppedFiles: (filePaths: string[], targetDeviceId?: string) => Promise<any>;
  pickAndSendFiles: (targetDeviceId?: string) => Promise<boolean>;
  pickAndSendFolder?: (targetDeviceId?: string) => Promise<boolean>;
  updateDeviceName: (deviceId: string, newName: string) => Promise<boolean>;
  removeDevice: (deviceId: string) => Promise<boolean>;
  toggleDeviceReceive: (deviceId: string, enabled: boolean) => Promise<boolean>;
  getDeviceHistory: (deviceId: string) => Promise<any[]>;
  toggleAutostart: (enable: boolean) => Promise<boolean>;
  minimizeWindow: () => void;
  maximizeWindow?: () => void;
  fillWindow?: () => void;
  closeWindow: () => void;
  resizeWindow?: (width: number, height: number) => void;
  startDragging?: () => Promise<void> | void;
  pairDevice: (input: string) => Promise<{ success: boolean; peer?: any; error?: string }>;
  unpairDevice: (deviceId?: string) => Promise<boolean>;
  getDiscoveredPeers: () => Promise<any[]>;
  scanNearbyPeers: () => Promise<any[]>;
  onPeersUpdate: (callback: (peers: any[]) => void) => () => void;
  onStatusUpdate: (callback: (status: any) => void) => () => void;
  onProgressUpdate: (callback: (progress: any) => void) => () => void;
  platform: string;
  version: string;
  setUpnpEnabled: (enable: boolean) => Promise<import("./components/settings/UpnpStatusSection").UpnpStatus>;
  getUpnpStatus: () => Promise<any>;
  checkForUpdates: () => Promise<any>;
  installUpdate: () => Promise<void>;
  getUpdateStatus?: () => Promise<UpdateStateInfo>;
  onUpdateAvailable: (callback: (version: string) => void) => () => void;
  onUpdateDownloaded: (callback: (version: string) => void) => () => void;
  onUpdateStatus?: (callback: (state: UpdateStateInfo) => void) => () => void;
  onUpdateProgress?: (callback: (progress: UpdateProgressInfo) => void) => () => void;
  cancelTransfer?: () => Promise<boolean>;
  respondPairingRequest?: (requestId: string, approved: boolean) => Promise<boolean>;
  onPairingRequired?: (callback: (id: string) => void) => () => void;
  onPairingRequest?: (callback: (request: { requestId: string; deviceId: string; deviceName: string; ip: string; port: number }) => void) => () => void;
  getMobileShareInfo?: () => Promise<{ ips: string[]; port: number; token: string; url: string; computerName: string }>;
  regenerateMobileToken?: () => Promise<{ ips: string[]; port: number; token: string; url: string; computerName: string }>;
  getLogs?: () => Promise<LogEntry[]>;
  clearLogs?: () => Promise<boolean>;
  openLogsFolder?: () => Promise<boolean>;
  onLogEntry?: (callback: (entry: LogEntry) => void) => () => void;
  onLogsCleared?: (callback: () => void) => () => void;
  onDragDrop?: (callback: (payload: DragDropPayload) => void) => () => void;
}

export type DragDropPayload =
  | { type: 'enter'; paths: string[]; position: { x: number; y: number } }
  | { type: 'over'; position: { x: number; y: number } }
  | { type: 'drop'; paths: string[]; position: { x: number; y: number } }
  | { type: 'leave' };

export interface UpdateProgressInfo {
  percent: number;
  transferred: number;
  total: number;
  bytesPerSecond: number;
}

export interface UpdateStateInfo {
  status: 'idle' | 'checking' | 'available' | 'downloading' | 'downloaded' | 'not-available' | 'error';
  version?: string;
  percent?: number;
  transferred?: number;
  total?: number;
  bytesPerSecond?: number;
  error?: string;
}

export interface LogEntry {
  id: string;
  timestamp: number;
  level: 'info' | 'warn' | 'error' | 'debug';
  tag: string;
  message: string;
  details?: string;
}

declare global {
  interface Window {
    macdrop: MacDropApi;
  }
}
