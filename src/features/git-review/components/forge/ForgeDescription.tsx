import { useMemo, useState } from 'react';

import { ImageDown } from 'lucide-react';

import { TiptapViewer } from '@/components/TiptapEditor';
import type { ChatFigure } from '@/components/TiptapEditor/extensions/chatImage';
import { Button } from '@/components/ui/button';

import { useRemoteImages } from '../../api/forge';
import { pictureAlts, prepareMarkdown } from '../../model/forgeMarkdown';
import { plural } from '../../model/format';


export interface ForgeDescriptionProps {
  reviewId: string;
  markdown: string;
  /** The change request's own address, which relative links are resolved against. */
  webUrl: string;
}

/**
 * The description, drawn as chat draws a message (design §12.11). Forge text
 * is untrusted (design §13): raw HTML is turned into Markdown or dropped, links
 * are checked, and a picture is shown only after the reader asks for it, when
 * the backend fetches it, so this page never contacts the host.
 */
export function ForgeDescription({ reviewId, markdown, webUrl }: ForgeDescriptionProps) {
  const prepared = useMemo(() => prepareMarkdown(markdown, webUrl), [markdown, webUrl]);
  const [asked, setAsked] = useState(false);
  const fetched = useRemoteImages(reviewId, prepared.images, asked);
  const alts = useMemo(() => pictureAlts(prepared.text), [prepared.text]);

  const figures = useMemo<ChatFigure[]>(
    () =>
      fetched.flatMap((image, at): ChatFigure[] => {
        if (image.data === undefined) return [];
        const ref = `img-${at + 1}`;
        return [
          {
            ref,
            url: image.data,
            caption: alts.get(ref) || 'Picture from the description',
            width: 0,
            height: 0,
            sourceUrl: null,
            sourceTitle: null,
            license: null,
            attribution: null,
            citationNumber: null,
          },
        ];
      }),
    [alts, fetched],
  );
  const loading = fetched.some((image) => image.isPending && image.fetchStatus !== 'idle');
  const failed = fetched.filter((image) => image.isError).length;

  if (prepared.text === '' && prepared.images.length === 0) {
    return <p className="px-3 py-3 text-xs text-text-muted">No description.</p>;
  }

  return (
    <div className="flex flex-col gap-2 px-3 py-3">
      <div className="min-w-0 font-sans text-ui leading-relaxed text-text-primary wrap-break-word">
        {/* Given even with nothing in it: the viewer then loads no picture address of its own. */}
        <TiptapViewer content={prepared.text} diagrams={false} images={figures} streaming={loading} />
      </div>
      {prepared.images.length > 0 && !asked && (
        <div className="flex flex-wrap items-center gap-2 text-xs text-text-muted">
          <Button type="button" size="sm" variant="outline" onClick={() => setAsked(true)}>
            <ImageDown aria-hidden="true" />
            Load {plural(prepared.images.length, 'image', 'images')}
          </Button>
          <span>Lattice fetches them for you, so this page never contacts the host.</span>
        </div>
      )}
      {failed > 0 && (
        <p role="status" className="text-xs text-warning-fg">
          {plural(failed, 'image', 'images')} couldn&apos;t be loaded.
        </p>
      )}
    </div>
  );
}
