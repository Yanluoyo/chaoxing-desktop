import React from 'react';
import { TriangleAlert, PlugZap } from 'lucide-react';
import { Group, SwitchRow, FieldRow, TextInput, SelectInput } from '../components.jsx';

const PROVIDERS = [
  { id: 'TikuYanxi', name: '言溪题库', desc: '按次计费 Token 题库，解析速度快，覆盖主流公共课' },
  { id: 'TikuGo', name: 'GO 题库', desc: '免费公共题库，支持 Token 解除限流' },
  { id: 'TikuLike', name: 'LIKE 知识库', desc: '支持 AI 解析、视觉识图与联网搜索' },
  { id: 'TikuAdapter', name: 'TikuAdapter', desc: '自建兼容接口服务（需填写 url）' },
  { id: 'AI', name: 'OpenAI 兼容大模型', desc: 'DeepSeek、GPT、通义等任意 OpenAI 协议接口' },
  { id: 'SiliconFlow', name: '硅基流动 SiliconFlow', desc: '国产高性价比大模型推理服务' },
  { id: 'TikuManual', name: '手动输入（仅 CLI 可用）', desc: '桌面端不弹窗输入，桌面运行请改用上方自动题库' },
];

export default function TikuView({ config, setTiku, setCommon, onTestLlm, testingLlm }) {
  const tiku = config.tiku;
  const common = config.common;
  const active = React.useMemo(
    () => String(tiku.provider || '').split(',').map((s) => s.trim()).filter(Boolean),
    [tiku.provider],
  );

  const toggleProvider = (id, checked) => {
    const next = active.filter((x) => x !== id);
    if (checked) next.push(id);
    setTiku('provider', next.join(','));
  };

  return (
    <div className="page-content">
      <div className="settings-grid">
        <div className="settings-col">
          <Group label="题库选择与回退顺序（按顺序自动回退）">
            {PROVIDERS.map((p) => {
              const idx = active.indexOf(p.id);
              return (
                <SwitchRow
                  key={p.id}
                  label={p.name}
                  badge={idx >= 0 && active.length > 1 ? <span className="provider-order-tag">{idx + 1}</span> : null}
                  desc={p.desc}
                  checked={idx >= 0}
                  onChange={(v) => toggleProvider(p.id, v)}
                />
              );
            })}
            {active.length === 0 && (
              <div className="callout callout-info" style={{ marginTop: 0 }}>
                未选择题库时将跳过章节测验（对应 Python 的题库未启用逻辑）。若手动填写了 provider 名称，也可在下方核对。
              </div>
            )}
            <FieldRow
              label="Provider 标识串"
              desc="多个用英文逗号分隔；右侧与上方开关实时同步"
            >
              <TextInput value={tiku.provider} onChange={(v) => setTiku('provider', v)} mono width={214} />
            </FieldRow>
          </Group>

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
                  达到最低题库覆盖率后将直接提交试卷，提交后通常无法撤回。首次实测建议关闭。
                </div>
              </div>
            )}
            <FieldRow label="最低题库覆盖率 cover_rate" desc="可提交题目占总题数的最低比例">
              <TextInput value={tiku.cover_rate} onChange={(v) => setTiku('cover_rate', v)} width={110} />
            </FieldRow>
            <FieldRow label="搜题间隔 delay（秒）" desc="避免高频请求题库导致封禁">
              <TextInput value={tiku.delay} onChange={(v) => setTiku('delay', v)} width={110} />
            </FieldRow>
            <SwitchRow
              label="启动时检查大模型连接"
              desc="配置为大模型题库时先验证接口可用性"
              checked={String(tiku.check_llm_connection) === 'true'}
              onChange={(v) => setTiku('check_llm_connection', v ? 'true' : 'false')}
            />
            <SwitchRow
              label="答错自动重做"
              desc="检查作业成绩，低于覆盖率要求时自动重新作答"
              checked={!!common.work_redo_enabled}
              onChange={(v) => setCommon('work_redo_enabled', v)}
            />
            <FieldRow label="最大重做次数 work_max_retries">
              <TextInput value={common.work_max_retries} onChange={(v) => setCommon('work_max_retries', parseInt(v, 10) || 3)} width={90} />
            </FieldRow>
            <div className="group-row">
              <div className="row-text">
                <div className="row-label">大模型连通性测试</div>
                <div className="row-desc">立即按当前表单参数向 AI / 硅基流动接口发起一次握手验证</div>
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
          <Group label="言溪 / LIKE 知识库">
            <FieldRow label="Token（多个用英文逗号分隔）" stack>
              <TextInput value={tiku.tokens} onChange={(v) => setTiku('tokens', v)} placeholder="token1,token2" mono width="100%" />
            </FieldRow>
            <FieldRow label="LIKE 模型 likeapi_model">
              <TextInput value={tiku.likeapi_model} onChange={(v) => setTiku('likeapi_model', v)} width={150} />
            </FieldRow>
            <FieldRow label="LIKE 重试次数 likeapi_retry_times">
              <TextInput value={tiku.likeapi_retry_times} onChange={(v) => setTiku('likeapi_retry_times', v)} width={80} />
            </FieldRow>
            <SwitchRow
              label="LIKE 联网搜索"
              checked={String(tiku.likeapi_search) === 'true'}
              onChange={(v) => setTiku('likeapi_search', v ? 'true' : 'false')}
            />
            <SwitchRow
              label="LIKE 视觉识图"
              checked={String(tiku.likeapi_vision) === 'true'}
              onChange={(v) => setTiku('likeapi_vision', v ? 'true' : 'false')}
            />
            <SwitchRow
              label="LIKE 失败重试"
              checked={String(tiku.likeapi_retry) === 'true'}
              onChange={(v) => setTiku('likeapi_retry', v ? 'true' : 'false')}
            />
          </Group>

          <Group label="TikuAdapter 与 GO 题库">
            <FieldRow label="TikuAdapter 接口地址 url" stack>
              <TextInput value={tiku.url} onChange={(v) => setTiku('url', v)} placeholder="http://127.0.0.1:8000/query" mono width="100%" />
            </FieldRow>
            <FieldRow label="GO 题库解除限流 Token（可选）" desc="对应 go_authorization">
              <TextInput value={tiku.go_authorization} onChange={(v) => setTiku('go_authorization', v)} width={170} />
            </FieldRow>
            <FieldRow label="GO 最小请求间隔（秒）go_min_interval">
              <TextInput value={tiku.go_min_interval} onChange={(v) => setTiku('go_min_interval', v)} width={80} />
            </FieldRow>
            <FieldRow label="GO 重试次数 / 退避系数">
              <div style={{ display: 'flex', gap: 8 }}>
                <TextInput value={tiku.go_retry_times} onChange={(v) => setTiku('go_retry_times', v)} width={76} />
                <TextInput value={tiku.go_retry_backoff} onChange={(v) => setTiku('go_retry_backoff', v)} width={76} />
              </div>
            </FieldRow>
          </Group>

          <Group label="OpenAI 兼容大模型 (AI)">
            <FieldRow label="接口地址 Endpoint" stack>
              <TextInput value={tiku.endpoint} onChange={(v) => setTiku('endpoint', v)} placeholder="https://api.deepseek.com/v1" mono width="100%" />
            </FieldRow>
            <FieldRow label="API Key" stack>
              <TextInput type="password" value={tiku.key} onChange={(v) => setTiku('key', v)} mono width="100%" />
            </FieldRow>
            <FieldRow label="模型名称 model">
              <TextInput value={tiku.model} onChange={(v) => setTiku('model', v)} placeholder="deepseek-chat" mono width={185} />
            </FieldRow>
            <FieldRow label="请求最小间隔（秒）">
              <TextInput value={tiku.min_interval_seconds} onChange={(v) => setTiku('min_interval_seconds', v)} width={90} />
            </FieldRow>
            <FieldRow label="HTTP 代理（可选）">
              <TextInput value={tiku.http_proxy} onChange={(v) => setTiku('http_proxy', v)} placeholder="http://127.0.0.1:7890" mono width={185} />
            </FieldRow>
          </Group>

          <Group label="硅基流动 SiliconFlow">
            <FieldRow label="API Key" stack>
              <TextInput type="password" value={tiku.siliconflow_key} onChange={(v) => setTiku('siliconflow_key', v)} mono width="100%" />
            </FieldRow>
            <FieldRow label="模型 model">
              <TextInput value={tiku.siliconflow_model} onChange={(v) => setTiku('siliconflow_model', v)} mono width={185} />
            </FieldRow>
            <FieldRow label="接口地址 endpoint">
              <TextInput value={tiku.siliconflow_endpoint} onChange={(v) => setTiku('siliconflow_endpoint', v)} mono width={185} />
            </FieldRow>
          </Group>
        </div>
      </div>
    </div>
  );
}
