For contributors

- The containerlab suite has nodes whose logins ask a question (PAM with a
  one-time code and an expired password, a TACACS+ server with a code in
  front of a cEOS, a device behind a jump host that asks) and a
  `lab_login_questions` check: each question is shown, a wrong code is one
  attempt and no lockout, a job names the question. It passed on the lab
  on 2026-12-20 [85].
