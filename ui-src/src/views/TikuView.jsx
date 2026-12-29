import React from 'react';
import { TriangleAlert, PlugZap } from 'lucide-react';
import { Group, SwitchRow, FieldRow, TextInput, SelectInput } from '../components.jsx';

const PRESETS = [
  { id: 'custom', label: '自定义接口', endpoint: '', model: '' },
  { id: 'deepseek', label: 'DeepSeek（深度求索）', endpoint: 'https://api.deepseek.com/v1', model: 'deepseek-chat' },
  { id: 'qwen', label: '阿里云百炼 · 通义千问', endpoint: 'https://dashscope.aliyuncs.com/compatible-mode/v1', model: 'qwen-plus' },
  { id: 'openai', label: 'OpenAI', endpoint: 'https://api.openai.com/v1', model: 'gpt-4o-mini' },
  { id: 'moonshot', label: 'Moonshot · Kimi', endpoint: 'https://api.moonshot.cn/v1', model: 'moonshot-v1-8k' },
  { id: 'zhipu', label: '智谱 GLM', endpoint: 'https://open.bigmodel.cn/api/paas/v4', model: 'glm-4-flash' },
];

export default function TikuView({ config, setTiku, setCommon, onTestLlm, testingLlm }) {
  const tiku = config.tiku;
  const common = config.common;

  const applyPreset = (id) => {
    const p = PRESETS.find((x) => x.id === id);
    if (!p || p.id === 'custom') return;
    setTiku('endpoint', p.endpoint);
    setTiku('model', p.model);
  };

  return (
    <div className="page-content">
      <div className="settings-grid">
        <div className="settings-col">
          <Group label="AI 接口配置（OpenAI 兼容协议）">
            <FieldRow label="快速选择服务商" desc="选择后自动填入接口地址和推荐模型，不影响已填写的 Key">
              <SelectInput
                value="custom"
                onChange={applyPreset}
                options={PRESETS.map((p) => ({ value: p.id, label: p.label }))}
                ariaLabel="快速选择服务商"
                width={210}
              />
            </FieldRow>
            <FieldRow label="接口地址 Endpoint" stack>
              <TextInput
                value={tiku.endpoint}
                onChange={(v) => setTiku('endpoint', v)}
                placeholder="https://api.deepseek.com/v1"
                mono
                width="100%"
              />
            </FieldRow>
            <FieldRow label="API Key" stack>
              <TextInput
                type="password"
                value={tiku.key}
                onChange={(v) => setTiku('key', v)}
                placeholder="sk-..."
                mono
                width="100%"
              />
            </FieldRow>
            <FieldRow label="模型名称 model" desc="例如 deepseek-chat、gpt-4o-mini、qwen-plus">
              <TextInput value={tiku.model} onChange={(v) => setTiku('model', v)} placeholder="deepseek-chat" mono width={200} />
            </FieldRow>
            <FieldRow label="请求最小间隔（秒）" desc="两次 AI 请求之间的最小等待时间，避免触发接口限流">
              <TextInput value={tiku.min_interval_seconds} onChange={(v) => setTiku('min_interval_seconds', v)} width={90} />
            </FieldRow>
            <FieldRow label="HTTP 代理（可选）" desc="访问 OpenAI 等海外接口时需要，留空则直连">
              <TextInput value={tiku.http_proxy} onChange={(v) => setTiku('http_proxy', v)} placeholder="http://127.0.0.1:7890" mono width={200} />
            </FieldRow>
            <div className="group-row">
              <div className="row-text">
                <div className="row-label">大模型连通性测试</div>
                <div className="row-desc">按上方参数发送一次测试提问，验证接口地址、Key 和模型是否可用</div>
              </div>
              <button className="btn" onClick={onTestLlm} disabled={testingLlm}>
                <PlugZap size={14} strokeWidth={1.8} />
                {testingLlm ? '测试中…' : '测试连接'}
              </button>
            </div>
          </Group>

          <Group label="判断题真值 / 假值词表">
            <FieldRow label="判定为「正确」的词 true_list" stack>
              <TextInput value={tiku.true_list} onChange={(v) => setTiku('true_list', v)} mono width="100%" />
            </FieldRow>
            <FieldRow label="判定为「错误」的词 false_list" stack>
              <TextInput value={tiku.false_list} onChange={(v) => setTiku('false_list', v)} mono width="100%" />
            </FieldRow>
          </Group>
        </div>

        <div className="settings-col">
          <Group label="提交策略与重做">
            <SwitchRow
              label="达到覆盖率后正式提交答案"
              desc="关闭（推荐默认）：只保存答案到草稿，可在网页端核对后再提交"
              checked={String(tiku.submit) === 'true'}
              onChange={(v) => setTiku('submit', v ? 'true' : 'false')}
            />
            {String(tiku.submit) === 'true' && (
              <div className="callout callout-warn">
                <TriangleAlert size={15} strokeWidth={2} />
                <div>
                  <div className="callout-strong">正式提交模式已开启</div>
                  达到最低覆盖率后将直接提交试卷，提交后通常无法撤回。首次实测建议关闭。
                </div>
              </div>
            )}
            <FieldRow label="最低答案覆盖率 cover_rate" desc="AI 成功给出答案的题目占总题数的最低比例">
              <TextInput value={tiku.cover_rate} onChange={(v) => setTiku('cover_rate', v)} width={110} />
            </FieldRow>
            <FieldRow label="搜题间隔 delay（秒）" desc="每题请求 AI 的额外等待时间，进一步降低接口压力">
              <TextInput value={tiku.delay} onChange={(v) => setTiku('delay', v)} width={110} />
            </FieldRow>
            <SwitchRow
              label="启动时检查大模型连接"
              desc="开启学习前自动验证 AI 接口可用性"
              checked={String(tiku.check_llm_connection) === 'true'}
              onChange={(v) => setTiku('check_llm_connection', v ? 'true' : 'false')}
            />
            <SwitchRow
              label="答错自动重做"
              desc="检查作业成绩，存在错题时携带错误反馈让 AI 重新作答"
              checked={!!common.work_redo_enabled}
              onChange={(v) => setCommon('work_redo_enabled', v)}
            />
            <FieldRow label="最大重做次数 work_max_retries">
              <TextInput value={common.work_max_retries} onChange={(v) => setCommon('work_max_retries', parseInt(v, 10) || 3)} width={90} />
            </FieldRow>
          </Group>
        </div>
      </div>
    </div>
  );
}
