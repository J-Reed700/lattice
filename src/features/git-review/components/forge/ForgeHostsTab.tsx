import { PageHeader } from '@/components/ui/PageHeader';

import { ForgeHostsSettings } from './ForgeHostsSettings';
import { EVERY_NOUN_PLURAL } from '../../model/forgeLabels';

/**
 * Settings → Studio & Review → Code hosts (design §11.8): the page Settings shows for
 * this tab. The list itself is `ForgeHostsSettings`, which the Review page
 * also opens in a dialog.
 */
export function ForgeHostsTab() {
  return (
    <>
      <PageHeader title="Code hosts" description={`Where Lattice reads ${EVERY_NOUN_PLURAL} from, and publishes your comments to when you choose.`} />
      <ForgeHostsSettings />
    </>
  );
}
