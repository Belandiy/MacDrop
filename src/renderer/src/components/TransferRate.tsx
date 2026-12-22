import { useTranslation } from '../i18n';

interface Sample {
  speedBps: number;
  bytesTransferred: number;
  totalBytes: number;
}

export function TransferRate({ progress }: { progress: Sample }) {
  const { t } = useTranslation();
  const { speedBps, bytesTransferred, totalBytes } = progress;
  const remaining = totalBytes - bytesTransferred;
  const seconds = speedBps > 0 ? Math.ceil(remaining / speedBps) : 0;
  const eta = totalBytes > 0 && remaining <= 0
    ? t('transfers.finishing')
    : seconds > 0
      ? seconds < 60
        ? t('transfers.secLeft', { sec: seconds })
        : t('transfers.minLeft', { min: Math.ceil(seconds / 60) })
      : '';

  return <span>{(speedBps / 1_000_000).toFixed(1)} MB/s{eta && ` • ${eta}`}</span>;
}
