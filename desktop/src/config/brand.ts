export const APP_NAME = "Dustpan";

export const PROTECTED_GUARDRAILS = [
  {
    title: "项目源码与 .git",
    detail: "只处理可重建依赖与构建产物，源码目录与仓库历史永不触碰。",
  },
  {
    title: "密钥与凭据目录",
    detail: ".ssh、.aws、密码库及 Agent 登录凭据目录硬隔离。",
  },
  {
    title: "系统诊断与占用中文件",
    detail: "跳过 Windows Diagnostics 转储与正在被进程锁定的文件。",
  },
  {
    title: "浏览器敏感数据表",
    detail: "密码、书签、银行卡与 Cookie 永不自动删除。",
  },
];
