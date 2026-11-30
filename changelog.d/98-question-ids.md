Security

- A login answer or host-key decision now names the question it answers.
  On a chain of jump hosts, a second click on one hop's question that
  arrived once the next hop had asked could be taken as the answer to the
  next hop's question, trusting its host key or sending it the login. The
  same held for a click on a question from before a reconnect. Such an
  answer is now dropped, and the question waiting stays asked [98].
