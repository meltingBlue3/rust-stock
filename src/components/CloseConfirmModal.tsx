export type CloseConfirmModalProps = {
  open: boolean;
  enabledAlertCount: number;
  busy: boolean;
  onCancel: () => void;
  onHideToTray: () => Promise<void>;
  onConfirmQuit: () => Promise<void>;
};

export function CloseConfirmModal({
  open,
  enabledAlertCount,
  busy,
  onCancel,
  onHideToTray,
  onConfirmQuit,
}: CloseConfirmModalProps) {
  if (!open) return null;

  return (
    <div
      className="modal-scrim open"
      role="dialog"
      aria-modal="true"
      aria-labelledby="close-modal-title"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !busy) {
          onCancel();
        }
      }}
    >
      <div className="modal-card close-modal-card">
        <div className="modal-head">
          <span id="close-modal-title">关闭 Rust Stock</span>
          <button
            type="button"
            className="modal-close-btn"
            disabled={busy}
            aria-label="取消关闭"
            onClick={onCancel}
          >
            ×
          </button>
        </div>
        <div className="modal-body">
          <p className="close-modal-copy">
            隐藏到系统托盘后，后台会继续监控
            {enabledAlertCount > 0 ? (
              <strong> {enabledAlertCount} 条已启用价位预警</strong>
            ) : (
              "自选行情与价位预警"
            )}
            并发送 Windows 系统通知；选择确认退出将停止全部后台监控任务。
          </p>
        </div>
        <div className="modal-foot">
          <button
            type="button"
            className="btn-secondary"
            disabled={busy}
            onClick={onCancel}
          >
            取消
          </button>
          <button
            type="button"
            className="btn-danger"
            disabled={busy}
            onClick={() => void onConfirmQuit()}
          >
            确认退出（停止监控）
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={busy}
            onClick={() => void onHideToTray()}
          >
            隐藏至托盘
          </button>
        </div>
      </div>
    </div>
  );
}
