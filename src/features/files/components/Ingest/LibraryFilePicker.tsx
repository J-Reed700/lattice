import { useState } from 'react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/Checkbox';
import { settingsFieldClass } from '@/components/ui/SettingsSection';
import { useApi } from '@/contexts/ApiContext';
import { fetchLibraryDocuments } from '@/features/files/hooks/useLibraryDocumentsQuery';
import { getErrorMessage } from '@/lib/errorUtils';
import type { DocumentMetadata } from '@/types/fileBrowser';

export function LibraryFilePicker({ onAdd, disabled }: { onAdd: (paths: string[]) => void; disabled: boolean }) {
  const api = useApi();
  const [documents, setDocuments] = useState<DocumentMetadata[] | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState('');
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const load = async () => {
    setLoading(true); setError('');
    try {
      const all = await fetchLibraryDocuments(api);
      setDocuments(all.filter(document => document.filePath && !/^https?:/.test(document.filePath)));
    } catch (err) { setError(getErrorMessage(err)); } finally { setLoading(false); }
  };
  const visible = documents?.filter(doc => `${doc.fileName} ${doc.filePath}`.toLowerCase().includes(filter.toLowerCase())) ?? [];
  return <div className="mt-3 space-y-3">
    <Button variant="ghost" disabled={disabled || loading} onClick={() => { if (documents) setDocuments(null); else void load(); }}>
      {loading ? 'Loading library…' : documents ? 'Close library picker' : 'Choose files already in library'}
    </Button>
    {error && <p role="alert" className="text-sm text-danger-fg">{error}</p>}
    {documents && <div className="space-y-3 rounded-xl border border-border-subtle bg-surface p-4">
      <p className="text-sm text-text-secondary">Update related-source settings for files already in your library. Existing documents and their spaces stay linked.</p>
      <input aria-label="Filter library files" placeholder="Find files by name" value={filter} onChange={event => setFilter(event.target.value)} className={`${settingsFieldClass} w-full`} />
      <div className="flex items-center justify-between text-xs text-text-muted">
        <span className="tabular-nums">{visible.length} files · {selected.size} selected (up to 100)</span>
        <button type="button" disabled={disabled || visible.length > 100} className="font-medium text-accent hover:underline disabled:opacity-50" onClick={() => setSelected(new Set(visible.map(doc => doc.filePath)))}>Select matching files</button>
      </div>
      <div className="max-h-60 divide-y divide-border-subtle overflow-y-auto border-y border-border-subtle">
        {visible.map((doc) => {
          const isChecked = selected.has(doc.filePath);
          const isRowDisabled = disabled || (!isChecked && selected.size >= 100);
          return (
            <div key={doc.id} className="py-2" title={doc.filePath}>
              <Checkbox
                checked={isChecked}
                disabled={isRowDisabled}
                label={doc.fileName}
                onCheckedChange={(checked) =>
                  setSelected((current) => {
                    const next = new Set(current);
                    if (checked) next.add(doc.filePath);
                    else next.delete(doc.filePath);
                    return next;
                  })
                }
              />
            </div>
          );
        })}
      </div>
      <Button disabled={disabled || selected.size === 0} onClick={() => { onAdd(Array.from(selected)); setDocuments(null); setSelected(new Set()); }}>Use {selected.size} saved {selected.size === 1 ? 'file' : 'files'}</Button>
    </div>}
  </div>;
}
