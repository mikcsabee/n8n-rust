import {
  ApplicationError,
  type IExecuteFunctions,
  type INodeExecutionData,
  type INodeType,
  type INodeTypeDescription,
  NodeConnectionTypes, NodeOperationError
} from 'n8n-workflow';
import { compile, load, TemplateVariables } from './markdown.utils.js';

export class MDPrompt implements INodeType {
  description: INodeTypeDescription = {
    displayName: 'MDPrompt',
    name: 'mdprompt',
    group: ['input'],
    version: 1,
    description: 'Markdown Prompt',
    defaults: {
      name: 'Markdown Prompt',
    },
    inputs: [NodeConnectionTypes.Main],
    outputs: [NodeConnectionTypes.Main],
    usableAsTool: true,
    properties: [
      {
        displayName: 'Mode',
        name: 'mode',
        type: 'options',
        noDataExpression: true,
        options: [
          {
            name: 'Load',
            value: 'load',
            description: 'Load a markdown file',
          },
          {
            name: 'Compile',
            value: 'compile',
            description: 'Compile a prompt with variables',
          },
        ],
        default: 'load',
        description: 'Choose a Markdown prompt mode',
      },
      {
        displayName: 'File Path',
        name: 'filePath',
        type: 'string',
        default: '',
        placeholder: 'Path for the Markdown file',
        description: 'Path for the Markdown file',
        displayOptions: {
          show: { mode: ['load'] },
        },
      },
      {
        displayName: 'Prompt',
        name: 'prompt',
        type: 'string',
        default: '',
        placeholder: 'Prompt to compile',
        description: 'The prompt to compile',
        displayOptions: {
          show: { mode: ['compile'] },
        },
      },
      {
        displayName: 'Template Variables',
        name: 'variables',
        placeholder: 'Add a new template variable',
        description: 'A template variable key and it\'s value',
        type: 'fixedCollection',
        displayOptions: {
          show: { mode: ['compile'] },
        },
        typeOptions: {
          multipleValues: true,
          sortable: true,
        },
        default: {},
        options: [
          {
            displayName: 'Variables',
            name: 'array',
            values: [
              {
                displayName: 'The Template Variable Name',
                name: 'key',
                type: 'string',
                default: '',
                placeholder: 'Variable Name',
                requiresDataPath: 'single',
                description: 'The Name of the Template Variable'
              },
              {
                displayName: 'The Template Variable Value',
                name: 'value',
                type: 'string',
                default: '',
                placeholder: 'Variable Value',
                description: 'The Value of the Template Variable',
              },
            ],
          },
        ],
      }
    ],
  };

  async execute(this: IExecuteFunctions): Promise<INodeExecutionData[][]> {
    const mode = this.getNodeParameter('mode', 0) as string;

    if (mode === 'load') {
      const path = this.getNodeParameter('filePath', 0) as string;
      const map = await load(path);

      return [[{ json: map }]];
    }
    if (mode === 'compile') {
      const prompt = this.getNodeParameter('prompt', 0) as string;
      if (!prompt || prompt.trim() === '') {
        throw new NodeOperationError(this.getNode(), 'Prompt is required');
      }

      const vars = this.getNodeParameter('variables', 0) as TemplateVariables;

      const compiledPrompt = compile(prompt, vars?.array ?? []);

      return [[{ json: { compiledPrompt } }]];
    }

    throw new ApplicationError(`Unknown mode: ${mode}`);
  }
}
