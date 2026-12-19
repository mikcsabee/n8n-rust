import { ApplicationError, type IDataObject } from 'n8n-workflow';
import type { RootContent } from "mdast";
import fs from "node:fs";
import { isAbsolute, relative, resolve, sep } from "node:path";

export interface KeyValue {
  key: string;
  value: string;
}

export interface TemplateVariables {
  array: KeyValue[];
}

async function getValidPath(filePath: string): Promise<string> {
  const configured = process.env.N8N_RUST_PROMPT_ROOT;
  if (!configured || !isAbsolute(configured)) {
    throw new ApplicationError('Configure an absolute N8N_RUST_PROMPT_ROOT');
  }
  if (/[:\\]/.test(filePath) || filePath.split('/').some(s => !s || s === '.' || s === '..')) {
    throw new ApplicationError('Prompt path denied');
  }
  const root = await fs.promises.realpath(configured);
  const target = await fs.promises.realpath(resolve(root, filePath));
  const rel = relative(root, target);
  if (!rel || rel === '..' || rel.startsWith('..' + sep) || isAbsolute(rel)) {
    throw new ApplicationError('Prompt path denied');
  }
  return target;
}

async function loadMarkdownFile(filePath: string): Promise<string> {
  const validPath = await getValidPath(filePath);
  return fs.promises.readFile(validPath, 'utf-8');
}

async function getMarkdownNodes(text: string): Promise<RootContent[]> {
    // Dynamically import ESM modules
  const { unified } = await import("unified");
  const { default: remarkParse } = await import("remark-parse"); // remark-parse is typically a default export

  const processor = unified().use(remarkParse);
  const parseTree = processor.parse(text);
  return parseTree.children;
}

function getPromptFromMarkdown(nodes: RootContent[]): IDataObject {
	const result: IDataObject = Object.create(null);

	if(nodes.length < 2) {
		throw new ApplicationError("No prompts found in the markdown text");
	}

	for (let index = 1; index < nodes.length; index++) {
		const previousNode = nodes[index - 1];
		const currentNode = nodes[index];

		const isPromptBlock = previousNode.type === "heading" && currentNode.type === "code" && currentNode.lang === "prompt";
		const isJsonBlock = previousNode.type === "heading" && currentNode.type === "code" && currentNode.lang === "json";

		if(isPromptBlock || isJsonBlock) {
			let title = undefined;
			if(previousNode.depth === 1 && previousNode.children[0]?.type === "text") {
				title = previousNode.children[0]?.value;
			}
			const blockContent = currentNode.value;

			if(title && blockContent) {
				if(isJsonBlock) {
					try {
						result[title] = JSON.parse(blockContent);
					} catch (error) {
						throw new ApplicationError(`Invalid JSON in block "${title}": ${(error as Error).message}`);
					}
				} else {
					result[title] = blockContent;
				}
			}
		}
	}

	return result;
}

export async function load(path: string): Promise<IDataObject> {
  if (!path || path.trim() === '') {
    throw new ApplicationError('Path is required');
  }

  const markdownFile: string = await loadMarkdownFile(path);

  const nodes = await getMarkdownNodes(markdownFile);

  return getPromptFromMarkdown(nodes);
}

export function compile(prompt: string, values: KeyValue[]): string {
  return prompt.replace(/\$([a-zA-Z0-9_]+)/g, (match: string, key: string) => {
    const value = values.find(v => v.key === key)?.value;
    if (value === undefined) {
      throw new ApplicationError(`Missing variable: ${key}`);
    }
    if (value === null) { // TODO: verify this branch
      return match;
    }
    return typeof value === 'object' ? JSON.stringify(value) : String(value);
  });
}
