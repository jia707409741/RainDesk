// 工具专属页面注册表：按插件 id 选择页面工厂，未注册的工具仍在列表里用通用动作操作。
import { createMybatisPage } from './mybatis.js';
import { createTxt2dbPage } from './txt2db.js';
import { createDb2txtPage } from './db2txt.js';
import { createCompressPage } from './compress.js';

const PAGE_FACTORIES = {
  'mybatis-sql-restorer': createMybatisPage,
  txt2db: createTxt2dbPage,
  db2txt: createDb2txtPage,
  'raindesk-compress-plugin': createCompressPage,
};

export function hasDedicatedPage(tool) {
  return Boolean(PAGE_FACTORIES[tool?.id]);
}

export function createDedicatedPage({ tool, invokeTool, notify }) {
  const factory = PAGE_FACTORIES[tool?.id];
  return factory ? factory({ tool, invokeTool, notify }) : null;
}
