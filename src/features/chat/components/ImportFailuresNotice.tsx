import { useQuery } from '@tanstack/react-query';
import { AlertTriangle } from 'lucide-react';
import { Link } from 'react-router';

import { useApi } from '@/contexts/ApiContext';
import { BATCH_IMPORT_JOBS_QUERY_KEY, getBatchJobDetails, listAllBatchJobs } from '@/utils/batchHistory';

/** Durable import history, including failures that finished while Chat was open. */
export function ImportFailuresNotice() {
  const api = useApi();
  const { data, error } = useQuery({
    queryKey: [...BATCH_IMPORT_JOBS_QUERY_KEY, 'coverage'],
    queryFn: async () => {
      const jobs = (await listAllBatchJobs(api)).filter(job => job.jobType === 'file_import');
      const failed = jobs.reduce((sum, job) => sum + job.failedItems, 0);
      const active = jobs.some(job => ['pending', 'running'].includes(job.status));
      const details = await Promise.all(jobs.filter(job => job.failedItems > 0).slice(0, 3).map(job => getBatchJobDetails(job.id, api)));
      const names = details.flatMap(job => job.items.filter(item => item.status === 'failed').map(item => item.target.split(/[\\/]/).pop() || item.target));
      return { failed, active, names };
    },
    staleTime: 15_000,
    refetchInterval: 15_000,
    refetchOnMount: 'always',
  });
  if (!data?.failed && !data?.active && !error) return null;

  return (
    <div role="status" className="flex items-center gap-2 border-b border-border-subtle bg-surface-sunken/60 px-3.5 py-2 text-xs text-text-secondary @md:px-6">
      <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
      <p className="min-w-0 leading-snug">
        {error
          ? 'Import status is unavailable. Source coverage could not be checked.'
          : data?.failed
            ? `${data.failed} ${data.failed === 1 ? 'file failed' : 'files failed'} to import${data.names.length ? `: ${data.names.slice(0, 3).join(', ')}${data.failed > 3 ? '…' : ''}` : ''}. Review or retry the failed files.`
            : 'Files are still importing. Some sources are not ready to search yet.'}{' '}
        <Link to="/ingest?tab=history" className="font-medium text-accent underline-offset-2 transition-colors duration-fast hover:text-accent-hover hover:underline">
          Review import history
        </Link>
      </p>
    </div>
  );
}
