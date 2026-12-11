// The icons the ":" list of the editor offers: a small set for notes and work logs, found by
// Korean or English words. The character itself is what gets written into the Markdown.
export interface Emoji {
  ch: string;
  /** Shown beside it. */
  name: string;
  /** Words it is found by (lower case, space separated). */
  words: string;
}

const RAW: [string, string, string][] = [
  ['✅', '완료', 'check done ok 체크 완료 확인 끝'],
  ['☑️', '체크', 'check box 체크 선택'],
  ['❌', '안 됨', 'x no fail cross 실패 취소 엑스 안됨'],
  ['⚠️', '주의', 'warning caution 주의 경고 위험'],
  ['❗', '중요', 'important exclamation 중요 느낌표'],
  ['❓', '질문', 'question 질문 물음표 확인필요'],
  ['🚨', '긴급', 'alert urgent siren 긴급 경보 비상'],
  ['🔥', '불', 'fire hot 불 화재 급함 핫'],
  ['💡', '아이디어', 'idea bulb tip 아이디어 전구 팁 생각'],
  ['📌', '고정', 'pin 핀 고정 중요'],
  ['📍', '위치', 'location pin 위치 장소'],
  ['⭐', '별', 'star favorite 별 즐겨찾기 중요'],
  ['🎯', '목표', 'target goal 목표 타겟'],
  ['🚀', '출시', 'rocket launch release 로켓 출시 배포 시작'],
  ['🏁', '마감', 'finish flag 마감 종료 깃발'],
  ['🚩', '깃발', 'flag risk 깃발 리스크 표시'],
  ['⏳', '진행 중', 'hourglass progress wait 진행 대기 모래시계'],
  ['⏰', '시간', 'alarm clock time 시간 알람 마감'],
  ['📅', '일정', 'calendar date schedule 달력 일정 날짜'],
  ['🗓️', '달력', 'calendar plan 달력 계획 기간'],
  ['📝', '메모', 'memo note write 메모 노트 작성 기록'],
  ['📄', '문서', 'document page 문서 페이지 파일'],
  ['📋', '목록', 'clipboard list 목록 체크리스트 클립보드'],
  ['📁', '폴더', 'folder 폴더 프로젝트'],
  ['📂', '열린 폴더', 'open folder 폴더 열기'],
  ['📎', '첨부', 'clip attach 첨부 클립'],
  ['🔗', '링크', 'link url 링크 연결'],
  ['📊', '차트', 'chart graph stats 차트 그래프 통계'],
  ['📈', '상승', 'up increase growth 상승 증가 성장'],
  ['📉', '하락', 'down decrease 하락 감소'],
  ['🔍', '검색', 'search find 검색 찾기 조사 확인'],
  ['🔎', '검토', 'review inspect 검토 조사'],
  ['🔧', '수정', 'wrench fix tool 수정 고침 도구 설정'],
  ['🛠️', '작업', 'tools build work 작업 도구 개발'],
  ['⚙️', '설정', 'gear settings config 설정 톱니 환경'],
  ['🐛', '버그', 'bug 버그 오류 벌레'],
  ['🧪', '테스트', 'test experiment 테스트 실험 검증'],
  ['🔬', '분석', 'microscope research 분석 연구'],
  ['💻', '개발', 'laptop computer code 개발 컴퓨터 노트북 코드'],
  ['🖥️', '서버', 'desktop server monitor 서버 모니터 pc'],
  ['📱', '모바일', 'phone mobile 모바일 폰 앱'],
  ['🤖', '로봇', 'robot ai bot 로봇 봇 인공지능'],
  ['🧠', '모델', 'brain model ai 모델 두뇌 학습'],
  ['📷', '카메라', 'camera photo 카메라 사진 촬영'],
  ['🎥', '영상', 'video movie 영상 비디오 동영상'],
  ['🔊', '소리', 'sound speaker audio 소리 오디오 스피커 tts'],
  ['🎤', '마이크', 'mic microphone 마이크 음성'],
  ['📡', '통신', 'antenna network signal 통신 네트워크 신호'],
  ['🌐', '웹', 'web globe internet 웹 인터넷 도메인'],
  ['🔒', '잠금', 'lock secure 잠금 보안'],
  ['🔓', '열림', 'unlock open 해제 열림'],
  ['🔑', '키', 'key token 키 열쇠 토큰 비밀번호'],
  ['🛡️', '보안', 'shield security 보안 방어'],
  ['💾', '저장', 'save disk 저장 디스크 백업'],
  ['🗄️', '데이터', 'database storage db 데이터 저장소 디비'],
  ['📦', '패키지', 'package box release 패키지 상자 배포'],
  ['🚚', '배송', 'delivery truck 배송 이동 전달'],
  ['🚗', '차량', 'car vehicle 차 차량 주정차'],
  ['🅿️', '주차', 'parking 주차 정차'],
  ['💨', '연기', 'smoke wind 연기 바람'],
  ['🌙', '야간', 'night moon dark 밤 야간 저조도'],
  ['☀️', '주간', 'sun day 낮 주간 날씨 맑음'],
  ['🌧️', '비', 'rain weather 비 날씨'],
  ['💰', '비용', 'money cost budget 비용 돈 예산'],
  ['🧾', '견적', 'receipt invoice 영수증 견적 정산'],
  ['🤝', '협의', 'handshake deal 협의 계약 합의 미팅'],
  ['👤', '담당자', 'person user contact 담당자 사람 사용자 컨택'],
  ['👥', '팀', 'people team 팀 사람들 회의'],
  ['📞', '전화', 'phone call 전화 통화 연락'],
  ['✉️', '메일', 'mail email 메일 이메일'],
  ['💬', '의견', 'comment chat talk 의견 댓글 대화 코멘트'],
  ['📣', '공지', 'announce megaphone 공지 알림 발표'],
  ['🏢', '회사', 'office company 회사 사무실 고객사'],
  ['🏠', '집', 'home house 집 홈'],
  ['👍', '좋음', 'good thumbs up ok 좋음 굿 승인'],
  ['👎', '나쁨', 'bad thumbs down 나쁨 반려'],
  ['👀', '확인 중', 'eyes watching review 확인 보는중 검토'],
  ['🙏', '부탁', 'please thanks 부탁 감사 요청'],
  ['🎉', '축하', 'party celebrate 축하 완성 성공'],
  ['🙂', '웃음', 'smile happy 웃음 좋음'],
  ['😅', '진땀', 'sweat oops 진땀 민망'],
  ['🤔', '고민', 'thinking hmm 고민 생각 검토'],
  ['😢', '슬픔', 'sad cry 슬픔 아쉬움'],
  ['➡️', '다음', 'right arrow next 다음 화살표 오른쪽'],
  ['⬅️', '이전', 'left arrow prev 이전 화살표 왼쪽'],
  ['⬆️', '위', 'up arrow 위 화살표 상향'],
  ['⬇️', '아래', 'down arrow 아래 화살표 하향'],
  ['🔄', '반복', 'repeat sync refresh 반복 동기화 재시도'],
  ['➕', '추가', 'plus add 추가 더하기'],
  ['➖', '제외', 'minus remove 제외 빼기'],
  ['🟢', '정상', 'green ok normal 정상 초록 운영'],
  ['🟡', '보류', 'yellow hold 보류 노랑 대기'],
  ['🔴', '문제', 'red error stop 문제 빨강 중단 장애'],
  ['🔵', '정보', 'blue info 정보 파랑 참고'],
  ['⚪', '미정', 'white none 미정 없음'],
  ['1️⃣', '1', 'one 1 하나 첫째'],
  ['2️⃣', '2', 'two 2 둘 둘째'],
  ['3️⃣', '3', 'three 3 셋 셋째'],
];

export const EMOJI: Emoji[] = RAW.map(([ch, name, words]) => ({ ch, name, words }));

/** Icons whose name or one of whose words starts with the text (a name may also contain it). */
export function findEmoji(query: string, max = 8): Emoji[] {
  const q = query.normalize('NFC').toLowerCase().trim();
  if (!q) return [];
  const starts: Emoji[] = [];
  const has: Emoji[] = [];
  for (const e of EMOJI) {
    const name = e.name.replace(/\s/g, '').toLowerCase();
    if (name.startsWith(q) || e.words.split(' ').some((w) => w.startsWith(q))) starts.push(e);
    else if (name.includes(q)) has.push(e);
  }
  return [...starts, ...has].slice(0, max);
}
