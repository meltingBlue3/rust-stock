export type CloseConfirmModalProps = {
  open: boolean;
  enabledAlertCount: number;
  signalCount: number;
  unusualCount: number;
  planCount: number;
  busy: boolean;
  onCancel: () => void;
  onHideToTray: () => Promise<void>;
  onConfirmQuit: () => Promise<void>;
};

export function CloseConfirmModal({
  open,
  enabledAlertCount,
  signalCount,
  unusualCount,
  planCount,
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
          <p className="close-modal-copy">隐藏到系统托盘后继续运行后台任务。确认退出会停止监控。</p>
          <dl className="close-monitor-counts">
            <div><dt>信号监控池</dt><dd>{signalCount} 只</dd></div>
            <div><dt>价位预警</dt><dd>{enabledAlertCount} 条</dd></div>
            <div><dt>通达信异动</dt><dd>{unusualCount} 路市场</dd></div>
            <div><dt>操作计划监控</dt><dd>{planCount} 份生效</dd></div>
          </dl>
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
