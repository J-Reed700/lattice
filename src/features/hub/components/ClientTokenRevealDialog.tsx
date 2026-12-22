import { useEffect, useRef, useState } from 'react';

import { Check, Copy, KeyRound } from 'lucide-react';
import { useBlocker } from 'react-router';

import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from '@/components/ui';
import type { HubClientTokenResultDto } from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

interface ClientTokenRevealDialogProps {
  /** Ephemeral one-time token result; never stored in React Query cache. */
  result: HubClientTokenResultDto | null;
  onClose: () => void;
}

export function ClientTokenRevealDialog({ result, onClose }: ClientTokenRevealDialogProps) {
  // Mounted per token, so the check marks and their timer go when the dialog does.
  return result ? <TokenReveal result={result} onClose={onClose} /> : null;
}

function TokenReveal({ result, onClose }: { result: HubClientTokenResultDto; onClose: () => void }) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const resetTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(resetTimer.current), []);
  // A shortcut or the palette would otherwise leave the page and lose a token shown only once.
  useBlocker(true);

  const copyText = async (key: string, value: string, label: string) => {
    window.clearTimeout(resetTimer.current);
    setCopiedKey(null);
    try {
      await navigator.clipboard.writeText(value);
    } catch {
      toast.error(`Could not copy the ${label}`, { message: 'Select the text and copy it yourself.' });
      return;
    }
    setCopiedKey(key);
    toast.success(`Copied ${label}`);
    resetTimer.current = window.setTimeout(() => setCopiedKey(null), 2000);
  };

  const copyIcon = (key: string, className: string) => {
    const Icon = copiedKey === key ? Check : Copy;
    return <Icon className={className} />;
  };

  const claudeCodeSnippet = `claude mcp add --transport http lattice "${result.mcpEndpoint}" \\\n  --header "Authorization: Bearer ${result.token}"`;

  const desktopJsonSnippet = JSON.stringify(
    {
      mcpServers: {
        lattice: {
          url: result.mcpEndpoint,
          headers: {
            Authorization: `Bearer ${result.token}`,
          },
        },
      },
    },
    null,
    2,
  );

  const stdioSnippet = JSON.stringify(
    {
      mcpServers: {
        lattice: {
          command: 'lattice-mcp-stdio',
          args: ['--hub', result.mcpEndpoint],
          env: {
            LATTICE_HUB_TOKEN: result.token,
          },
        },
      },
    },
    null,
    2,
  );

  return (
    // No `onOpenChange`: Esc or a stray click must not throw away a token shown only once.
    <Dialog open>
      <DialogContent className="max-w-xl" hideClose>
        <div className="flex items-center gap-2">
          <KeyRound className="h-4 w-4 text-accent" />
          <DialogTitle>Save bearer token for {result.name}</DialogTitle>
        </div>
        <DialogDescription>
          This 256-bit token is shown <strong>once</strong>. Lattice stores only its SHA-256
          digest and cannot reveal it again — if lost, rotate the token.
        </DialogDescription>

        <div className="mt-3 space-y-4">
          <div className="flex items-center gap-2 rounded-lg border border-border-default bg-surface-sunken px-3 py-2">
            <code
              data-testid="hub-one-time-token"
              className="min-w-0 flex-1 break-all font-mono text-xs text-text-primary select-all"
            >
              {result.token}
            </code>
            <Button
              size="sm"
              variant="outline"
              onClick={() => void copyText('token', result.token, 'bearer token')}
            >
              {copyIcon('token', 'mr-1 h-3.5 w-3.5')}
              Copy
            </Button>
          </div>

          <Tabs defaultValue="claude-code">
            <TabsList>
              <TabsTrigger value="claude-code">Claude Code</TabsTrigger>
              <TabsTrigger value="http-json">Claude Desktop / Cursor</TabsTrigger>
              <TabsTrigger value="stdio">Stdio Bridge (Builder)</TabsTrigger>
            </TabsList>

            <TabsContent value="claude-code" className="mt-2">
              <pre className="overflow-x-auto rounded-lg border border-border-subtle bg-surface-sunken p-3 font-mono text-xxs text-text-secondary">
                {claudeCodeSnippet}
              </pre>
              <div className="mt-1.5 flex justify-end">
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void copyText('cc', claudeCodeSnippet, 'Claude Code command')}
                >
                  {copyIcon('cc', 'mr-1 h-3 w-3')}
                  Copy command
                </Button>
              </div>
            </TabsContent>

            <TabsContent value="http-json" className="mt-2">
              <pre className="overflow-x-auto rounded-lg border border-border-subtle bg-surface-sunken p-3 font-mono text-xxs text-text-secondary">
                {desktopJsonSnippet}
              </pre>
              <div className="mt-1.5 flex justify-end">
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void copyText('http', desktopJsonSnippet, 'MCP JSON config')}
                >
                  {copyIcon('http', 'mr-1 h-3 w-3')}
                  Copy JSON
                </Button>
              </div>
            </TabsContent>

            <TabsContent value="stdio" className="mt-2">
              <pre className="overflow-x-auto rounded-lg border border-border-subtle bg-surface-sunken p-3 font-mono text-xxs text-text-secondary">
                {stdioSnippet}
              </pre>
              <div className="mt-1.5 flex justify-end">
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void copyText('stdio', stdioSnippet, 'stdio bridge config')}
                >
                  {copyIcon('stdio', 'mr-1 h-3 w-3')}
                  Copy JSON
                </Button>
              </div>
            </TabsContent>
          </Tabs>

          <div className="flex justify-end pt-1">
            <Button size="sm" onClick={onClose}>
              I’ve saved this token
            </Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
