import { TransferRate } from './TransferRate';
import React from 'react';
import {
  Laptop,
  Monitor,
  Plus,
  ChevronRight,
  ChevronDown,
  ArrowDownCircle,
  ArrowUpCircle,
  RefreshCw,
  Wifi,
  Send,
  Globe,
  X,
  CheckCircle2,
  Smartphone
} from 'lucide-react';
import { PairedDevice } from './DeviceDetailView';
import { useSmoothProgress, ProgressData } from '../hooks/useSmoothProgress';
import { useTranslation } from '../i18n';

interface DeviceListProps {
  devices: PairedDevice[];
  onSelectDevice: (device: PairedDevice) => void;
  onOpenPairing: () => void;
  onQuickSend?: (deviceId: string) => void;
  currentProgress?: ProgressData | null;
}

function formatBytes(bytes: number): string {
  if (bytes === 0) return '0 B';
  const k = 1024;
  const sizes = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(1)) + ' ' + sizes[i];
}

interface DeviceListItemProps {
  device: PairedDevice;
  onClick: (device: PairedDevice) => void;
  onQuickSend?: (e: React.MouseEvent, deviceId: string) => void;
}

// ⚡ Bolt Performance Optimization:
// Wrapped DeviceListItem in React.memo to prevent re-renders when parent App updates frequently
const DeviceListItem: React.FC<DeviceListItemProps> = React.memo(({ device, onClick, onQuickSend }) => {
  const { t } = useTranslation();
  const isMobile = device.id === 'mobile-web';
  const isMac = device.id.startsWith('MAC') || device.originalName.toLowerCase().includes('mac');

  return (
    <div
      onClick={() => onClick(device)}
      className="flex items-center justify-between p-2.5 rounded-xl bg-[#171a23]/70 hover:bg-[#1f2330] border border-white/[0.06] hover:border-white/[0.14] transition-all cursor-pointer group"
    >
      <div className="flex items-center gap-3 truncate">
        {/* Icon with online indicator */}
        <div className="relative shrink-0">
          <div className={`w-9 h-9 rounded-xl flex items-center justify-center ${
            isMac
              ? 'bg-indigo-500/15 text-indigo-300 border border-indigo-500/30'
              : 'bg-cyan-500/15 text-cyan-300 border border-cyan-500/30'
          }`}>
            {isMobile ? <Smartphone className="w-4.5 h-4.5" /> : isMac ? <Laptop className="w-4.5 h-4.5" /> : <Monitor className="w-4.5 h-4.5" />}
          </div>
          {device.connectionMode === 'remote' ? (
            <span className="absolute -bottom-0.5 -right-0.5 w-3.5 h-3.5 rounded-full border-2 border-[#171a23] bg-cyan-500 shadow-sm shadow-cyan-500/50 flex items-center justify-center" title={t('devices.remoteInternet')}>
              <Globe className="w-2 h-2 text-white" />
            </span>
          ) : device.connectionMode === 'offline' ? (
            <span className="absolute -bottom-0.5 -right-0.5 w-2.5 h-2.5 rounded-full border-2 border-[#171a23] bg-slate-500 shadow-sm" title={t('devices.offline')} />
          ) : (
            <span className="absolute -bottom-0.5 -right-0.5 w-2.5 h-2.5 rounded-full border-2 border-[#171a23] bg-emerald-400 shadow-[0_0_8px_rgba(16,185,129,0.7)]" title={t('devices.wifi')} />
          )}
        </div>

        {/* Device Names */}
        <div className="truncate">
          <div className="text-xs font-semibold text-white group-hover:text-indigo-300 transition-colors flex items-center gap-1.5 truncate">
            <span>{device.customName || device.originalName}</span>
            {device.receiveEnabled === false && (
              <span className="text-[9px] bg-rose-500/15 text-rose-300 border border-rose-500/30 px-1.5 py-0.5 rounded font-medium shrink-0">
                {t('devices.receiveDisabled')}
              </span>
            )}
          </div>
          <div className="text-[10px] text-slate-400 flex items-center gap-1.5 truncate">
            <span className="truncate" title={device.originalName}>{device.originalName}</span>
            <span>•</span>
            <span className="font-mono text-slate-400">{device.id}</span>
            {device.connectionMode === 'remote' && (
              <>
                <span>•</span>
                <span className="text-[9px] text-cyan-300 bg-cyan-500/15 px-1.5 py-0.5 rounded border border-cyan-500/25 font-medium">{t('devices.remoteShort')}</span>
              </>
            )}
          </div>
        </div>
      </div>

      {/* Right side actions / arrow */}
      <div className="flex items-center gap-2 pl-2 shrink-0">
        {onQuickSend && (
          <button
            onClick={(e) => onQuickSend(e, device.id)}
            title={t('devices.sendTooltip')}
            className="p-1.5 rounded-lg bg-white/[0.05] hover:bg-white/[0.1] text-slate-400 hover:text-white transition-colors cursor-pointer"
          >
            <Send className="w-3 h-3" />
          </button>
        )}
        <div className="text-slate-500 group-hover:text-slate-300 transition-colors flex items-center gap-0.5 text-[11px]">
          <span className="hidden group-hover:inline text-[10px] text-slate-400">{t('devices.open')}</span>
          <ChevronRight className="w-4 h-4" />
        </div>
      </div>
    </div>
  );
});

interface ActiveTransferProgressProps {
  progress: ProgressData | null;
  isVisible: boolean;
  isCompleted: boolean;
  formatBytes: (bytes: number) => string;
}

// ⚡ Bolt Performance Optimization:
// Wrapped ActiveTransferProgress in React.memo to prevent re-renders of the progress bar if progress props don't change
const ActiveTransferProgress: React.FC<ActiveTransferProgressProps> = React.memo(({
  progress,
  isVisible,
  isCompleted,
  formatBytes
}) => {
  const { t } = useTranslation();
  const isBatch = Boolean(progress?.totalCount && progress.totalCount > 1);
  const percent = isCompleted
    ? 100
    : isBatch && progress?.batchTotalBytes && progress.batchTotalBytes > 0
    ? Math.min(100, Math.round(((progress.batchBytesTransferred || 0) / progress.batchTotalBytes) * 100))
    : progress && progress.totalBytes > 0
    ? Math.min(progress.completed === false ? 99 : 100, Math.round((progress.bytesTransferred / progress.totalBytes) * 100))
    : 0;

  return (
    <div
      className={`transition-all duration-300 ease-out overflow-hidden ${
        isVisible && progress
          ? 'max-h-36 opacity-100 mt-3 pt-3 border-t border-white/[0.08]'
          : 'max-h-0 opacity-0 mt-0 pt-0 border-t-0 pointer-events-none'
      }`}
    >
      {progress && (
        <div>
          <div className="flex items-center justify-between text-xs mb-1.5">
            <div className="flex items-center gap-1.5 font-semibold text-white truncate max-w-[240px]">
              {isCompleted ? (
                <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
              ) : progress.direction === 'incoming' ? (
                <ArrowDownCircle className="w-4 h-4 text-emerald-400 shrink-0" />
              ) : (
                <ArrowUpCircle className="w-4 h-4 text-cyan-400 shrink-0" />
              )}
              {isBatch && !isCompleted && (
                <span className="px-1.5 py-0.5 rounded bg-indigo-500/20 text-indigo-300 text-[10px] font-mono font-medium shrink-0">
                  {progress.currentIndex} / {progress.totalCount}
                </span>
              )}
              <span className="truncate">{progress.filename}</span>
              {progress.peerName && (
                <span className="text-[10px] text-slate-400 truncate">
                  ({progress.direction === 'incoming' ? t('transfers.from') : t('transfers.to')} {progress.peerName})
                </span>
              )}
            </div>
            <div className="flex items-center gap-2">
              <span className={`font-bold font-mono ${isCompleted ? 'text-emerald-400' : 'text-cyan-400'}`}>
                {percent}%
              </span>
              {!isCompleted && (
                <button
                  type="button"
                  onClick={async (e) => {
                    e.stopPropagation();
                    // @ts-ignore
                    if (window.macdrop?.cancelTransfer) {
                      // @ts-ignore
                      await window.macdrop.cancelTransfer();
                    }
                  }}
                  title={t('transfers.cancelTransfer')}
                  className="px-1.5 py-0.5 rounded-md bg-rose-500/15 hover:bg-rose-500/25 active:bg-rose-500/40 text-rose-400 hover:text-rose-300 transition-colors flex items-center gap-1 text-[10px] font-medium cursor-pointer"
                >
                  <X className="w-3 h-3" />
                  <span>{t('transfers.cancel')}</span>
                </button>
              )}
            </div>
          </div>

          <div className="w-full h-2 bg-white/[0.08] rounded-full overflow-hidden">
            <div
              className={`h-full rounded-full transition-all duration-300 ${
                isCompleted
                  ? 'bg-emerald-400 shadow-[0_0_12px_rgba(16,185,129,0.5)]'
                  : 'bg-gradient-to-r from-indigo-500 via-indigo-600 to-cyan-400 shadow-[0_0_12px_rgba(6,182,212,0.4)]'
              }`}
              style={{ width: `${percent}%` }}
            />
          </div>

          <div className="flex items-center justify-between text-[11px] text-slate-400 mt-1.5 font-mono">
            <span>
              {isCompleted
                ? isBatch
                  ? t('transfers.allFilesTransferred', { count: progress.totalCount || 0 })
                  : t('transfers.transferCompleted')
                : isBatch && progress.batchTotalBytes
                ? `${formatBytes(progress.batchBytesTransferred || 0)} / ${formatBytes(progress.batchTotalBytes)}`
                : `${formatBytes(progress.bytesTransferred)} / ${formatBytes(progress.totalBytes)}`}
            </span>
            <span className="flex items-center gap-1 text-slate-300">
              {isCompleted ? (
                <span className="text-emerald-400 text-[10px]">{t('transfers.readyDone')}</span>
              ) : (
                <>
                  <RefreshCw className="w-3 h-3 animate-spin text-cyan-400" />
                  <TransferRate progress={progress} />
                </>
              )}
            </span>
          </div>
        </div>
      )}
    </div>
  );
});

// ⚡ Bolt Performance Optimization:
// Wrapped DeviceList in React.memo. Prevents this component from re-rendering completely
// on every byte transferred (when the parent `App` component updates due to `currentProgress` changing)
// since `devices` reference stays stable during transfer.
export const DeviceList: React.FC<DeviceListProps> = React.memo(({
  devices,
  onSelectDevice,
  onOpenPairing,
  onQuickSend,
  currentProgress
}) => {
  const { t } = useTranslation();
  const [isExpanded, setIsExpanded] = React.useState(false);

  // Sort devices by last active interaction / lastSeen / pairedAt
  const sortedDevices = React.useMemo(() => {
    return [...devices].sort((a, b) => {
      const getLastActivity = (dev: PairedDevice) => {
        try {
          const stored = localStorage.getItem(`macdrop_last_active_${dev.id}`);
          if (stored) return parseInt(stored, 10);
        } catch {}
        return (dev.lastSeen || 0) || (new Date(dev.pairedAt).getTime() || 0);
      };
      return getLastActivity(b) - getLastActivity(a);
    });
  }, [devices]);

  const displayedDevices = isExpanded ? sortedDevices : sortedDevices.slice(0, 3);
  const hasMoreDevices = devices.length > 3;
  const hiddenCount = devices.length - 3;

  const handleDeviceClick = React.useCallback((device: PairedDevice) => {
    try {
      localStorage.setItem(`macdrop_last_active_${device.id}`, String(Date.now()));
    } catch {}
    onSelectDevice(device);
  }, [onSelectDevice]);

  const handleQuickSendClick = React.useCallback((e: React.MouseEvent, deviceId: string) => {
    e.stopPropagation();
    try {
      localStorage.setItem(`macdrop_last_active_${deviceId}`, String(Date.now()));
    } catch {}
    onQuickSend?.(deviceId);
  }, [onQuickSend]);

  const { progress, isVisible, isCompleted } = useSmoothProgress(currentProgress, 800);

  return (
    <div className="bg-[#111319]/90 border border-white/[0.08] rounded-2xl p-4 shadow-xl backdrop-blur-md transition-all space-y-3">
      {/* Header with Title and Add Device button */}
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2">
          <div className="w-2 h-2 rounded-full bg-indigo-400 shadow-[0_0_8px_rgba(99,102,241,0.6)]" />
          <h3 className="text-[11px] font-bold text-slate-400 uppercase tracking-wider">
            {hasMoreDevices && !isExpanded
              ? t('devices.countWithTotal', { count: 3, total: devices.length })
              : t('devices.count', { count: devices.length })}
          </h3>
        </div>

        <button
          onClick={onOpenPairing}
          className="flex items-center gap-1 text-xs bg-gradient-to-r from-indigo-600 to-indigo-700 hover:from-indigo-500 hover:to-indigo-600 active:scale-95 text-white font-semibold px-2.5 py-1 rounded-lg shadow-sm shadow-indigo-600/30 transition-all cursor-pointer"
        >
          <Plus className="w-3.5 h-3.5" />
          <span>{t('devices.pair')}</span>
        </button>
      </div>

      {/* Device List or Empty State */}
      {devices.length === 0 ? (
        <div className="bg-[#171a23]/60 border border-white/[0.06] rounded-xl p-4 text-center space-y-2">
          <div className="w-10 h-10 mx-auto rounded-xl bg-indigo-500/10 border border-indigo-500/20 flex items-center justify-center text-indigo-400">
            <Wifi className="w-5 h-5" />
          </div>
          <div>
            <p className="text-xs font-semibold text-slate-200">{t('devices.noDevices')}</p>
            <p className="text-[11px] text-slate-400">
              {t('devices.noDevicesDesc')}
            </p>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-2">
          {displayedDevices.map((device) => (
            <DeviceListItem
              key={device.id}
              device={device}
              onClick={handleDeviceClick}
              onQuickSend={onQuickSend ? handleQuickSendClick : undefined}
            />
          ))}

          {hasMoreDevices && (
            <button
              type="button"
              onClick={() => setIsExpanded((prev) => !prev)}
              className="w-full py-2 px-3 rounded-xl bg-white/[0.03] hover:bg-white/[0.07] active:scale-[0.99] border border-white/[0.06] hover:border-white/[0.12] text-xs font-semibold text-slate-300 hover:text-white transition-all flex items-center justify-center gap-1.5 shadow-sm group mt-0.5 cursor-pointer"
            >
              <span>
                {isExpanded
                  ? t('devices.collapse')
                  : t('devices.showAll', { count: hiddenCount })}
              </span>
              <ChevronDown
                className={`w-3.5 h-3.5 text-slate-400 group-hover:text-indigo-300 transition-transform duration-200 ${
                  isExpanded ? 'rotate-180 text-indigo-300' : ''
                }`}
              />
            </button>
          )}
        </div>
      )}

      {/* Active Transfer Progress Bar (Smooth Transition Container) */}
      <ActiveTransferProgress
        progress={progress}
        isVisible={isVisible}
        isCompleted={isCompleted}
        formatBytes={formatBytes}
      />
    </div>
  );
});
