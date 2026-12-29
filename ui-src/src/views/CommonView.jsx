import React from 'react';
import { Group, SwitchRow, FieldRow, TextInput, TextArea, SelectInput } from '../components.jsx';

const SPEED_OPTIONS = [
  { value: 1.0, label: '1×' },
  { value: 1.25, label: '1.25×' },
  { value: 1.5, label: '1.5×' },
  { value: 2.0, label: '2×' },
];

export default function CommonView({ config, setCommon }) {
  const common = config.common;
  return (
    <div className="page-content">
      <div className="settings-grid">
        <div className="settings-col">
          <Group label="账号与登录方式">
            <SwitchRow
              label="优先使用 Cookie 登录"
              desc="使用 config.ini 中保存的 Cookie 免密登录；Cookie 失效时自动回退账号密码"
              checked={!!common.use_cookies}
              onChange={(v) => setCommon('use_cookies', v)}
            />
            {!!common.use_cookies && (
              <FieldRow
                label="登录 Cookie（自动保存）"
                desc="登录成功后自动写入 config.ini 的 cookies 字段；也可手动粘贴 k=v; ... 格式的 Cookie"
                stack
              >
                <TextArea
                  value={common.cookies}
                  onChange={(v) => setCommon('cookies', v)}
                  placeholder="uname=...; _uid=...; vc3=..."
                  mono
                  rows={3}
                />
              </FieldRow>
            )}
            <FieldRow label="手机号 / 超星账号">
              <TextInput value={common.username} onChange={(v) => setCommon('username', v)} placeholder="11 位手机号" width={185} />
            </FieldRow>
            <FieldRow label="密码">
              <TextInput type="password" value={common.password} onChange={(v) => setCommon('password', v)} width={185} />
            </FieldRow>
          </Group>

          <Group label="章节学习次数">
            <SwitchRow
              label="完成后增加章节学习次数"
              desc="所有章节任务完成后自动刷章节学习次数（对应 add_learning_count）"
              checked={!!common.add_learning_count}
              onChange={(v) => setCommon('add_learning_count', v)}
            />
            <FieldRow label="目标总学习次数 target_count">
              <TextInput value={common.target_count} onChange={(v) => setCommon('target_count', parseInt(v, 10) || 100)} width={90} />
            </FieldRow>
          </Group>
        </div>

        <div className="settings-col">
          <Group label="执行与并发参数">
            <div className="group-row stack">
              <div className="row-text">
                <div className="row-label">视频播放倍速</div>
                <div className="row-desc">建议直接选最高</div>
              </div>
              <div className="speed-segmented" role="group" aria-label="视频播放倍速">
                {SPEED_OPTIONS.map((opt) => {
                  const current = Number(common.speed) || 1;
                  const active = Math.abs(current - opt.value) < 0.01;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      className={`speed-segment-btn${active ? ' active' : ''}`}
                      aria-pressed={active}
                      onClick={() => setCommon('speed', opt.value)}
                    >
                      {opt.label}
                    </button>
                  );
                })}
              </div>
            </div>
            <FieldRow label="同时进行的章节数量 jobs" desc="默认 4 个并发章节，请勿设置过高">
              <TextInput value={common.jobs} onChange={(v) => setCommon('jobs', parseInt(v, 10) || 4)} width={80} />
            </FieldRow>
            <FieldRow label="未开放章节处理策略 notopen_action">
              <SelectInput
                value={common.notopen_action}
                onChange={(v) => setCommon('notopen_action', v)}
                options={[
                  { value: 'retry', label: 'retry（最多重试 5 次）' },
                  { value: 'continue', label: 'continue（直接跳过）' },
                  { value: 'ask', label: 'ask（同 retry）' },
                ]}
                width={195}
              />
            </FieldRow>
            <FieldRow label="重试等待间隔（秒）retry_interval">
              <TextInput value={common.retry_interval} onChange={(v) => setCommon('retry_interval', parseFloat(v) || 0)} width={90} />
            </FieldRow>
            <SwitchRow
              label="开始前自动签到"
              desc="扫描课程内正在进行的签到活动；位置/手势码仅记录提示"
              checked={!!common.auto_sign}
              onChange={(v) => setCommon('auto_sign', v)}
            />
          </Group>
        </div>
      </div>
    </div>
  );
}
