import { EmptyState } from '@/components/EmptyState';
import { requestWindowReload } from '@/shared/runtime/reloadGuard';

export const DashboardError = ({ error }: { error: string }) => (
  <div className="flex h-full items-center justify-center overflow-auto bg-bg">
    <EmptyState
      title="Couldn't load Home."
      description={error}
      action={{ label: 'Try again', onClick: () => void requestWindowReload() }}
    />
  </div>
);
