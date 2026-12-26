import CodeBlockLowlight from '@tiptap/extension-code-block-lowlight';
import Highlight from '@tiptap/extension-highlight';
import Image from '@tiptap/extension-image';
import Link from '@tiptap/extension-link';
import { Placeholder } from '@tiptap/extension-placeholder';
import { Table, TableCell, TableHeader, TableRow } from '@tiptap/extension-table';
import { TaskItem } from '@tiptap/extension-task-item';
import { TaskList } from '@tiptap/extension-task-list';
import StarterKit from '@tiptap/starter-kit';
import { common, createLowlight } from 'lowlight';

import { CalloutAlerts } from './calloutAlerts';
import { ChatImage, type ChatImageHost } from './chatImage';
import { CodeBlockWithDiagrams } from './codeBlockView';
import { fileRefFromHref } from './fileRefs';
import { SlashMenu, type SlashMenuOptions } from './slashMenu';
import { Wikilink } from './wikilink';

import type { AnyExtension } from '@tiptap/core';

const lowlight = createLowlight(common);

export interface ExtensionConfig {
  placeholder?: string;
  editable?: boolean;
  onWikilinkClick?: (title: string) => void;
  /** Enables the `/` menu. Omitted by read-only viewers. */
  slashMenu?: SlashMenuOptions;
  /**
   * Draws ```mermaid fences as diagrams in a read-only editor (default on).
   * An editable editor always keeps the plain code block.
   */
  diagrams?: boolean;
  /**
   * A chat answer's pictures. When given, `img-N` refs resolve against it and
   * every other image address is a placeholder; when absent, images render as
   * plain images (documents, notes).
   */
  chatImages?: ChatImageHost;
  /**
   * Whether a `file://` address is a link, read when a link is parsed or set.
   * Only a viewer that draws such links as file chips (a folder's chat) says
   * yes; everywhere else the text is no link, whatever wrote it.
   */
  fileLinks?: () => boolean;
}

/** The scheme of a local file, as a browser reads it: ASCII controls and whitespace inside an address are dropped before it is looked at. */
// eslint-disable-next-line no-control-regex
const isFileUrl = (url: string): boolean => /^file:/i.test(url.replace(/[\u0000-\u001F\u007F\s]/g, ''));

export function createExtensions(config: ExtensionConfig = {}): AnyExtension[] {
  return [
    StarterKit.configure({
      codeBlock: false, // replaced by CodeBlockLowlight
      link: false, // registered below with custom attributes
    }),
    (config.diagrams === false ? CodeBlockLowlight : CodeBlockWithDiagrams).configure({
      lowlight,
      defaultLanguage: 'plaintext',
    }),
    Table.configure({ resizable: false }),
    TableRow,
    TableHeader,
    TableCell,
    TaskList,
    TaskItem.configure({ nested: true }),
    Link.configure({
      openOnClick: true,
      autolink: true,
      // Tiptap's own check reads `.-:` in its pattern as a character range, so
      // a relative address that starts with a letter (`src/main.rs#L12`) is
      // dropped and the link becomes plain text. An address that names a file
      // is kept, so an answer's link to a file in the folder still works. A
      // `file://` one is kept only where file chips are drawn (`fileLinks`).
      isAllowedUri: (url, ctx) =>
        ctx.defaultValidate(url) || (fileRefFromHref(url) !== null && (!isFileUrl(url) || (config.fileLinks?.() ?? false))),
      HTMLAttributes: {
        target: '_blank',
        rel: 'noopener noreferrer',
        class: 'text-[hsl(var(--accent))] hover:text-[hsl(var(--accent-hover))] underline transition-colors duration-fast',
      },
    }),
    config.chatImages
      ? ChatImage.configure({ inline: true, allowBase64: true, host: config.chatImages })
      : Image.configure({
        inline: true,
        allowBase64: true,
      }),
    Highlight.configure({
      multicolor: true,
    }),
    Wikilink.configure({
      onWikilinkClick: config.onWikilinkClick,
    }),
    CalloutAlerts,
    ...(config.slashMenu ? [SlashMenu.configure(config.slashMenu)] : []),
    ...(config.placeholder
      ? [Placeholder.configure({ placeholder: config.placeholder })]
      : []),
  ];
}
