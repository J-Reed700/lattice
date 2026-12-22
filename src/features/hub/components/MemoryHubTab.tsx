/**
 * Memory Hub Control Plane (`Settings → Storage & Backups → Memory Hub`).
 *
 * Organized into four focused underline sub-tabs so every boundary control
 * (Connection/Mode, Vaults & Sensitivity, Clients & Grants, Audit & Storage)
 * stays calm and uncluttered.
 */

import { PageHeader, Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui';

import { AuditActivitySection } from './AuditActivitySection';
import { ClientsGrantsSection } from './ClientsGrantsSection';
import { ConnectionModeSection } from './ConnectionModeSection';
import { VaultSensitivitySection } from './VaultSensitivitySection';

export function MemoryHubTab() {
  return (
    <div className="space-y-5">
      <PageHeader
        title="Memory Hub"
        description="Manage how external MCP agents and Lattice spokes connect to your vaults, memories, and documents."
      />

      <Tabs defaultValue="connection" className="space-y-5">
        <TabsList>
          <TabsTrigger value="connection">Connection &amp; Mode</TabsTrigger>
          <TabsTrigger value="vaults">Vaults &amp; Sensitivity</TabsTrigger>
          <TabsTrigger value="clients">Clients &amp; Grants</TabsTrigger>
          <TabsTrigger value="activity">Activity &amp; Storage</TabsTrigger>
        </TabsList>

        <TabsContent value="connection">
          <ConnectionModeSection />
        </TabsContent>

        <TabsContent value="vaults">
          <VaultSensitivitySection />
        </TabsContent>

        <TabsContent value="clients">
          <ClientsGrantsSection />
        </TabsContent>

        <TabsContent value="activity">
          <AuditActivitySection />
        </TabsContent>
      </Tabs>
    </div>
  );
}
